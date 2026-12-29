//! The emergency path: the kill switch's cancel and flatten and the MTM
//! breaker's flatten, through the gate and the router, against a broker
//! that plans from its own book. Nothing reaches a network.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use flinttrade_brokers::emergency::{
    EmergencyDispatcher, EmergencyEnv, EmergencyTarget, MtmCheck, Protections, Readiness,
    activate_kill_switch, plan_of, trip_mtm_breaker,
};
use flinttrade_brokers::live::LiveBand;
use flinttrade_brokers::router::{AccountAcls, WriteRouter};
use flinttrade_brokers::transport::TransportError;
use flinttrade_brokers::{
    Broker, GatedCancel, GatedModify, GatedPlace, GatedWrite, PlaceAck, WriteError, WriteSummary,
};
use flinttrade_core::brokers::{Broker as BrokerId, OrderStatus};
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_core::safety::algo_tag::{AlgoTagConfig, AlgoTagGuard};
use flinttrade_core::safety::emergency::{EmergencyPlan, EmergencyPolicy, EmergencyWrite};
use flinttrade_core::safety::gate::{ActorType, GateSecret, Mode, Payload, RequestIdentity, Value};
use flinttrade_core::safety::kill::KillSwitch;
use flinttrade_core::safety::mtm::{DEFAULT_DAILY_LOSS_LIMIT, MtmLatches};
use flinttrade_core::safety::rate::OrderRateLimiter;
use rust_decimal::Decimal;
use time::macros::{date, time};

fn run<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    match future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("a fake future waited"),
    }
}

fn now() -> IstDateTime {
    IstDateTime::new(date!(2026 - 12 - 21), time!(11:00))
}

fn router() -> WriteRouter {
    WriteRouter::new(
        AlgoTagGuard::new(Vec::<(String, AlgoTagConfig)>::new()),
        OrderRateLimiter::new(Vec::<(String, Option<Decimal>)>::new()),
        LiveBand::l1_default(),
    )
}

/// A broker with resting orders and open positions, which plans the
/// emergency writes from them.
#[derive(Default)]
struct Book {
    orders: RefCell<BTreeSet<String>>,
    positions: Cell<u32>,
    executed: RefCell<Vec<String>>,
    /// The next write is applied but its answer is lost.
    lose_next: Cell<bool>,
    /// The next write is not applied and its answer is lost.
    drop_next: Cell<bool>,
}

fn write(parent: &'static str, verb: &str) -> EmergencyWrite {
    let fields = [
        ("_op".to_owned(), Value::Text(verb.to_owned())),
        ("exchange".to_owned(), Value::Text("NSE".to_owned())),
    ];
    EmergencyWrite {
        parent_verb: parent,
        verb: verb.to_owned(),
        payload: Payload::new(fields.into_iter().collect()),
    }
}

impl Broker for Book {
    fn id(&self) -> BrokerId {
        BrokerId::Upstox
    }
    fn supports_algo_tag(&self) -> bool {
        false
    }
    fn read_only(&self) -> bool {
        false
    }
    async fn place(&self, _: GatedPlace, _: &str) -> Result<PlaceAck, WriteError> {
        unreachable!("an emergency never places an ordinary order")
    }
    async fn modify(&self, _: GatedModify) -> Result<(), WriteError> {
        unreachable!()
    }
    async fn cancel(&self, order: GatedCancel) -> Result<(), WriteError> {
        self.executed
            .borrow_mut()
            .push(format!("cancel {}", order.order_id()));
        self.orders.borrow_mut().remove(order.order_id());
        Ok(())
    }
    async fn execute(&self, order: GatedWrite) -> Result<WriteSummary, WriteError> {
        self.executed.borrow_mut().push(order.verb().to_owned());
        assert!(
            order.fields().contains_key("_emergency_policy"),
            "every emergency write carries its policy"
        );
        if self.drop_next.replace(false) {
            return Err(WriteError::Transport(TransportError::Failed));
        }
        let total = match order.verb() {
            "cancel_all_orders" => {
                let count = self.orders.borrow().len() as u64;
                self.orders.borrow_mut().clear();
                count
            }
            "exit_all_positions" => u64::from(self.positions.replace(0)),
            other => panic!("unexpected verb {other}"),
        };
        if self.lose_next.replace(false) {
            return Err(WriteError::Transport(TransportError::Failed));
        }
        Ok(WriteSummary {
            order_ids: Vec::new(),
            total,
            success: total,
            errors: Vec::new(),
        })
    }
    async fn plan_emergency_reduction(
        &self,
        _policy: EmergencyPolicy,
        _protected: &Protections,
    ) -> Result<Option<EmergencyPlan>, WriteError> {
        let mut writes = Vec::new();
        if !self.orders.borrow().is_empty() {
            writes.push(write("cancel_all_orders", "cancel_all_orders"));
        }
        if self.positions.get() > 0 {
            writes.push(write("exit_all_positions", "exit_all_positions"));
        }
        Ok(Some(plan_of(writes).unwrap()))
    }
    async fn exiting_units(&self, _: &str, _: &str, _: &str, _: Side) -> Result<i64, WriteError> {
        Ok(0)
    }
    async fn net_position(&self, _: &str, _: &str, _: &str) -> Result<i64, WriteError> {
        Ok(0)
    }
    async fn order_status(&self, _: &str) -> Result<OrderStatus, WriteError> {
        Err(WriteError::ReadInvalid)
    }
}

fn book(orders: &[&str], positions: u32) -> Book {
    let book = Book::default();
    book.orders
        .borrow_mut()
        .extend(orders.iter().map(|id| (*id).to_owned()));
    book.positions.set(positions);
    book
}

fn target(account: &str) -> EmergencyTarget {
    EmergencyTarget {
        request: RequestIdentity {
            jti: "jti-op".to_owned(),
            actor_type: ActorType::Human,
            actor_id: "operator".to_owned(),
            mode: Mode::Live,
            intent_source: None,
            external_nonce_hash: None,
        },
        adapter_id: "upstox".to_owned(),
        account_id: account.to_owned(),
    }
}

struct World {
    secret: GateSecret,
    acls: AccountAcls,
    seed: Cell<u8>,
}

impl World {
    fn new() -> Self {
        let mut acls = AccountAcls::new();
        acls.set("upstox", "A1", ["operator"]);
        acls.set("upstox", "A2", ["operator"]);
        Self {
            secret: GateSecret::new(&[9; 32]).unwrap(),
            acls,
            seed: Cell::new(1),
        }
    }
}

macro_rules! env {
    ($world:expr, $bytes:ident) => {{
        EmergencyEnv {
            secret: &$world.secret,
            backend_incarnation: Some("backend-1"),
            clock: &|| (now(), Decimal::from(1000)),
            pause: &|_| Box::pin(std::future::ready(())),
            acls: &$world.acls,
            gate_bytes: &mut $bytes,
        }
    }};
}

const READY: Readiness = Readiness {
    journal_ready: true,
    writes_drained: true,
};

#[test]
fn kill_switch_activation_cancels_open_orders_and_requests_flattening() {
    let world = World::new();
    let mut bytes = || {
        world.seed.set(world.seed.get() + 1);
        [world.seed.get(); 18]
    };
    let mut env = env!(world, bytes);
    let mut kill = KillSwitch::new();
    let mtm = MtmLatches::new();
    let mut router = router();
    let mut dispatcher = EmergencyDispatcher::default();
    let first = book(&["O1", "O2"], 2);
    let second = book(&[], 1);

    let (sequence, result) = run(activate_kill_switch(
        &mut kill,
        &mtm,
        "operator pressed the kill switch",
        READY,
        Some(&mut dispatcher),
        &mut router,
        &[(target("A1"), &first), (target("A2"), &second)],
        &mut env,
    ));
    assert_eq!(sequence, 1);
    assert!(kill.is_active(), "the switch stays latched");
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert_eq!(result.outcomes.len(), 4);
    assert_eq!(
        *first.executed.borrow(),
        ["cancel_all_orders", "exit_all_positions"]
    );
    assert_eq!(*second.executed.borrow(), ["exit_all_positions"]);
    assert!(first.orders.borrow().is_empty() && first.positions.get() == 0);
    // Each write went through the router's ledger as an emergency write.
    assert!(router.lifecycle().attempts().all(|a| a.emergency));
    assert_eq!(router.lifecycle().attempts().count(), 3);
}

#[test]
fn the_kill_switch_latches_even_when_its_dispatch_cannot_run() {
    for (readiness, dispatcher_bound, code) in [
        (
            Readiness {
                journal_ready: false,
                writes_drained: true,
            },
            true,
            "intent_journal_unavailable",
        ),
        (
            Readiness {
                journal_ready: true,
                writes_drained: false,
            },
            true,
            "normal_write_drain_timeout",
        ),
        (READY, false, "dispatcher_unavailable"),
    ] {
        let world = World::new();
        let mut bytes = || [1; 18];
        let mut env = env!(world, bytes);
        let mut kill = KillSwitch::new();
        let mut dispatcher = EmergencyDispatcher::default();
        let broker = book(&["O1"], 1);
        let (_, result) = run(activate_kill_switch(
            &mut kill,
            &MtmLatches::new(),
            "stop",
            readiness,
            dispatcher_bound.then_some(&mut dispatcher),
            &mut router(),
            &[(target("A1"), &broker)],
            &mut env,
        ));
        assert!(kill.is_active());
        assert!(!result.complete());
        assert_eq!(result.failure_codes(), [code, code]);
        assert!(broker.executed.borrow().is_empty());
    }
}

#[test]
fn a_broker_without_an_authoritative_read_back_fails_closed() {
    struct NoPlanner;
    impl Broker for NoPlanner {
        fn id(&self) -> BrokerId {
            BrokerId::Upstox
        }
        fn supports_algo_tag(&self) -> bool {
            false
        }
        fn read_only(&self) -> bool {
            false
        }
        async fn place(&self, _: GatedPlace, _: &str) -> Result<PlaceAck, WriteError> {
            unreachable!()
        }
        async fn modify(&self, _: GatedModify) -> Result<(), WriteError> {
            unreachable!()
        }
        async fn cancel(&self, _: GatedCancel) -> Result<(), WriteError> {
            unreachable!()
        }
        async fn exiting_units(
            &self,
            _: &str,
            _: &str,
            _: &str,
            _: Side,
        ) -> Result<i64, WriteError> {
            Ok(0)
        }
        async fn net_position(&self, _: &str, _: &str, _: &str) -> Result<i64, WriteError> {
            Ok(0)
        }
        async fn order_status(&self, _: &str) -> Result<OrderStatus, WriteError> {
            Err(WriteError::ReadInvalid)
        }
    }
    let world = World::new();
    let mut bytes = || [1; 18];
    let mut env = env!(world, bytes);
    let mut kill = KillSwitch::new();
    let (_, result) = run(activate_kill_switch(
        &mut kill,
        &MtmLatches::new(),
        "stop",
        READY,
        Some(&mut EmergencyDispatcher::default()),
        &mut router(),
        &[(target("A1"), &NoPlanner)],
        &mut env,
    ));
    assert!(kill.is_active());
    assert_eq!(
        result.failure_codes(),
        [
            "authoritative_readback_unavailable",
            "authoritative_readback_unavailable"
        ]
    );
}

#[test]
fn a_lost_emergency_answer_is_never_replayed() {
    let world = World::new();
    let mut bytes = || {
        world.seed.set(world.seed.get() + 1);
        [world.seed.get(); 18]
    };
    let mut env = env!(world, bytes);
    let mut kill = KillSwitch::new();
    let mut dispatcher = EmergencyDispatcher::default();
    let broker = book(&["O1"], 0);
    broker.drop_next.set(true);
    let (_, result) = run(activate_kill_switch(
        &mut kill,
        &MtmLatches::new(),
        "stop",
        READY,
        Some(&mut dispatcher),
        &mut router(),
        &[(target("A1"), &broker)],
        &mut env,
    ));
    // The cancel was sent once; its answer was lost and nothing was
    // applied, so the next read still shows the order, and the same write
    // is not sent again.
    assert_eq!(*broker.executed.borrow(), ["cancel_all_orders"]);
    assert!(!result.complete());
    assert_eq!(dispatcher.unresolved("upstox:A1"), 1);

    // A lost answer whose write was applied reads quiet and completes.
    let world = World::new();
    let mut bytes = || {
        world.seed.set(world.seed.get() + 1);
        [world.seed.get(); 18]
    };
    let mut env = env!(world, bytes);
    let mut dispatcher = EmergencyDispatcher::default();
    let applied = book(&["O1"], 0);
    applied.lose_next.set(true);
    let (_, result) = run(activate_kill_switch(
        &mut KillSwitch::new(),
        &MtmLatches::new(),
        "stop",
        READY,
        Some(&mut dispatcher),
        &mut router(),
        &[(target("A1"), &applied)],
        &mut env,
    ));
    assert!(result.complete());
    assert_eq!(*applied.executed.borrow(), ["cancel_all_orders"]);
    assert_eq!(dispatcher.unresolved("upstox:A1"), 0);
}

#[test]
fn an_emergency_write_still_needs_the_account_acl() {
    let mut world = World::new();
    world.acls = AccountAcls::new();
    let mut bytes = || [1; 18];
    let mut env = env!(world, bytes);
    let broker = book(&["O1"], 1);
    let (_, result) = run(activate_kill_switch(
        &mut KillSwitch::new(),
        &MtmLatches::new(),
        "stop",
        READY,
        Some(&mut EmergencyDispatcher::default()),
        &mut router(),
        &[(target("A1"), &broker)],
        &mut env,
    ));
    assert!(!result.complete());
    assert!(result.failure_codes().contains(&"safety_refused"));
    assert!(broker.executed.borrow().is_empty());
}

#[test]
fn the_mtm_breaker_flattens_the_breached_account_through_the_emergency_path() {
    let world = World::new();
    let mut bytes = || {
        world.seed.set(world.seed.get() + 1);
        [world.seed.get(); 18]
    };
    let mut env = env!(world, bytes);
    let kill = KillSwitch::new();
    let mut latches = MtmLatches::new();
    let mut router = router();
    let mut dispatcher = EmergencyDispatcher::default();
    let breached = book(&["O1"], 3);
    let check = |pnl: &str| MtmCheck {
        pnl: pnl.parse().unwrap(),
        limit: DEFAULT_DAILY_LOSS_LIMIT,
        session: Some(date!(2026 - 12 - 21)),
        reason: "daily loss",
    };

    // Inside the limit: nothing.
    let none = run(trip_mtm_breaker(
        &kill,
        &mut latches,
        check("-49999.99"),
        READY,
        Some(&mut dispatcher),
        &mut router,
        &target("A1"),
        &breached,
        &mut env,
    ));
    assert!(none.is_none());
    assert!(!latches.is_triggered());
    assert!(breached.executed.borrow().is_empty());

    // At the limit: latched and flattened, this account only.
    let result = run(trip_mtm_breaker(
        &kill,
        &mut latches,
        check("-50000"),
        READY,
        Some(&mut dispatcher),
        &mut router,
        &target("A1"),
        &breached,
        &mut env,
    ))
    .unwrap();
    assert!(latches.is_latched("upstox:A1"));
    assert!(!latches.is_latched("upstox:A2"));
    assert!(result.complete(), "{:?}", result.failure_codes());
    assert!(result.outcomes.iter().all(|o| o.selector == "upstox:A1"));
    assert_eq!(
        *breached.executed.borrow(),
        ["cancel_all_orders", "exit_all_positions"]
    );

    // An ordinary write for the account is now refused by the latch.
    assert!(latches.admit_write("upstox:A1", false).is_err());

    // A dispatch that cannot run leaves the latch set and sends nothing.
    let mut held = MtmLatches::new();
    let untouched = book(&["O9"], 1);
    let result = run(trip_mtm_breaker(
        &kill,
        &mut held,
        check("-60000"),
        Readiness {
            journal_ready: true,
            writes_drained: false,
        },
        Some(&mut dispatcher),
        &mut router,
        &target("A2"),
        &untouched,
        &mut env,
    ))
    .unwrap();
    assert!(held.is_latched("upstox:A2"));
    assert_eq!(
        result.failure_codes(),
        ["normal_write_drain_timeout", "normal_write_drain_timeout"]
    );
    assert!(untouched.executed.borrow().is_empty());
}
