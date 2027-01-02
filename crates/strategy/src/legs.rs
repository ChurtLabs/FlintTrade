//! Fills the orders of a strategy that chooses options: each of its entries
//! is a leg, with an option of its own and everything a [`PlainFiller`] does
//! for it.

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use time::Date;
use time::macros::time;

use crate::file::{FillTime, Right, Side};
use crate::orders::{
    Account, Ask, Candle, Filler as _, Leg, OptionAsk, OrderRequest, OrderState, OrderUpdate,
    Position, TOO_MANY_ENTRIES,
};
use crate::plain::{Desk, PlainFiller, PlainRules};

/// An option a leg trades.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OptionContract {
    /// What it is called where it is traded.
    pub name: String,
    /// A call or a put.
    pub right: Right,
    /// Its strike price.
    pub strike: Decimal,
    /// Its last day.
    pub expiry: Date,
    /// Units in one lot.
    pub lot_size: Decimal,
    /// The step its prices move in, when it is known.
    pub tick: Option<Decimal>,
}

impl OptionContract {
    /// What it pays when its underlying ends at `price`.
    #[must_use]
    pub fn worth(&self, price: Decimal) -> Decimal {
        let over = match self.right {
            Right::Call => price - self.strike,
            Right::Put => self.strike - price,
        };
        over.max(Decimal::ZERO)
    }
}

/// An entry's option and what became of it.
#[derive(Debug)]
pub struct OpenLeg<D> {
    /// The entry's name.
    pub id: String,
    /// The option.
    pub contract: OptionContract,
    /// Its orders.
    pub filler: PlainFiller<D>,
}

/// Every leg of a strategy.
#[derive(Debug)]
pub struct Legs<D> {
    rules: PlainRules,
    legs: Vec<OpenLeg<D>>,
    /// What the legs that were replaced made.
    settled: Decimal,
    opened_at: Option<IstDateTime>,
    /// The last price of the underlying.
    price: Option<Decimal>,
    /// The option each entry order was for.
    chosen: Vec<(u64, OptionContract)>,
}

impl<D: Desk> Legs<D> {
    /// Legs with nothing open. Their orders fill from the next price on,
    /// whatever `rules` say, and by each option's own lot and price step.
    #[must_use]
    pub const fn new(rules: PlainRules) -> Self {
        Self {
            rules,
            legs: Vec::new(),
            settled: Decimal::ZERO,
            opened_at: None,
            price: None,
            chosen: Vec::new(),
        }
    }

    /// The legs there are. One that is over stays until its entry opens
    /// another option.
    pub fn legs(&mut self) -> &mut [OpenLeg<D>] {
        &mut self.legs
    }

    /// The option each entry order was for, by the order's number.
    #[must_use]
    pub fn chosen(&self) -> &[(u64, OptionContract)] {
        &self.chosen
    }

    /// Moves on by one finished candle of the underlying. `of` gives the
    /// same candle of an option, or `None` when it was not traded. An option
    /// pays what it is worth at the close of its last day.
    pub fn candle(
        &mut self,
        candle: &Candle,
        of: &mut impl FnMut(&OptionContract) -> Option<Candle>,
    ) -> Vec<OrderUpdate> {
        let mut updates = Vec::new();
        for leg in self.legs.iter_mut().filter(|leg| !leg.filler.is_idle()) {
            let (today, expiry) = (candle.open_time.date(), leg.contract.expiry);
            if today > expiry {
                let price = leg.contract.worth(self.price.unwrap_or(candle.open));
                updates.extend(leg.filler.expire(price, candle.open_time));
                continue;
            }
            if let Some(its) = of(&leg.contract) {
                updates.extend(leg.filler.candle(&its));
            }
            if today == expiry && candle.close_time.time() >= time!(15:30) {
                let price = leg.contract.worth(candle.close);
                updates.extend(leg.filler.expire(price, candle.close_time));
            }
        }
        self.price = Some(candle.close);
        self.note_opening(candle.open_time);
        updates
    }

    /// Notes when the first leg opened from none, and that none is.
    pub fn note_opening(&mut self, at: IstDateTime) {
        let accounts = self.legs.iter().map(|leg| leg.filler.account());
        if accounts
            .into_iter()
            .all(|account| account.position.is_none())
        {
            self.opened_at = None;
        } else {
            self.opened_at.get_or_insert(at);
        }
    }

    /// Takes the orders the strategy asked for on `candle`, in order.
    /// `choose` finds an entry's option and where its orders go, or says with
    /// a code why there is none.
    pub fn submit(
        &mut self,
        candle: &Candle,
        requests: &[OrderRequest],
        choose: &mut impl FnMut(&OptionAsk) -> Result<(OptionContract, D), String>,
    ) -> Vec<OrderUpdate> {
        let mut updates = Vec::new();
        for request in requests {
            let one = std::slice::from_ref(request);
            let id = match &request.ask {
                Ask::Enter { id, .. } => {
                    match self.leg_for(id, request, choose, &mut updates) {
                        Ok(at) => updates.extend(self.legs[at].filler.submit(candle, one)),
                        Err(code) => updates.push(OrderUpdate {
                            number: request.number,
                            state: OrderState::Refused { code },
                        }),
                    }
                    continue;
                }
                Ask::Protect { id, .. } | Ask::Close { id, .. } | Ask::Cancel { id } => id,
            };
            for leg in &mut self.legs {
                if id.as_ref().is_none_or(|id| *id == leg.id) && !leg.filler.is_idle() {
                    updates.extend(leg.filler.submit(candle, one));
                }
            }
        }
        updates
    }

    /// The place of the leg that `request` opens.
    fn leg_for(
        &mut self,
        id: &str,
        request: &OrderRequest,
        choose: &mut impl FnMut(&OptionAsk) -> Result<(OptionContract, D), String>,
        updates: &mut Vec<OrderUpdate>,
    ) -> Result<usize, String> {
        let ask = request.option.as_ref().ok_or("no_option")?;
        let (contract, desk) = choose(ask)?;
        let old = self.legs.iter().position(|leg| leg.id == id);
        let at = match old {
            Some(at) if self.legs[at].contract == contract => at,
            Some(at) if self.legs[at].filler.account().position.is_some() => {
                return Err(TOO_MANY_ENTRIES.to_owned());
            }
            _ => {
                if let Some(at) = old {
                    let mut old = self.legs.remove(at);
                    updates.extend(old.filler.cancel_all());
                    self.settled += old.filler.account().equity.unwrap_or_default();
                }
                let rules = PlainRules {
                    fill: FillTime::NextOpen,
                    path: self.rules.path,
                    tick: contract.tick.or(self.rules.tick),
                    slippage: self.rules.slippage,
                    reversal: self.rules.reversal,
                    lot_size: contract.lot_size,
                    // So that its money is what it made.
                    equity: Some(Decimal::ZERO),
                };
                self.legs.push(OpenLeg {
                    id: id.to_owned(),
                    contract: contract.clone(),
                    filler: PlainFiller::through(rules, desk),
                });
                self.legs.len() - 1
            }
        };
        self.chosen.push((request.number, contract));
        Ok(at)
    }

    /// The account with every leg in it.
    #[must_use]
    pub fn account(&self) -> Account {
        let accounts = self.legs.iter().map(|leg| (leg, leg.filler.account()));
        let accounts: Vec<_> = accounts.collect();
        let mut made = Some(self.settled);
        let mut entries = 0;
        let mut legs = Vec::new();
        for (leg, account) in &accounts {
            made = made.zip(account.equity).and_then(|(a, b)| a.checked_add(b));
            if let Some(position) = &account.position {
                entries += position.entries;
                legs.push(Leg {
                    id: leg.id.clone(),
                    side: position.side,
                    units: position.units,
                    average_price: position.average_price,
                    price: leg.filler.last_price(),
                });
            }
        }
        let equity = self.rules.equity.zip(made);
        Account {
            position: self
                .opened_at
                .filter(|_| !legs.is_empty())
                .map(|at| Position {
                    side: Side::Buy,
                    units: legs.iter().map(|leg| leg.units).sum(),
                    average_price: Decimal::ZERO,
                    entries,
                    opened_at: at,
                }),
            waiting: accounts
                .into_iter()
                .flat_map(|(_, account)| account.waiting)
                .collect(),
            equity: equity.and_then(|(equity, made)| equity.checked_add(made)),
            lot_size: self.rules.lot_size,
            legs,
        }
    }
}
