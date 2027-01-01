//! Whole scripts in the sealed box, against trades worked out here.
//!
//! They need Python for WebAssembly, like the tests of `flinttrade-sandbox`:
//! `FLINTTRADE_SANDBOX_PYTHON=<folder> cargo test --release
//! -p flinttrade-script --test python -- --ignored`

use std::{path::PathBuf, sync::LazyLock, time::Duration};

use flinttrade_core::Decimal;
use flinttrade_core::ist::IstDateTime;
use flinttrade_sandbox::{Limits, Sandbox};
use flinttrade_script::{How, Other, Setup, Tested};
use flinttrade_strategy::orders::{Candle, FillReason, Side};
use flinttrade_strategy::plain::trades;

/// 09:15 IST on Monday 21 December 2026.
const MONDAY: i64 = 1_797_824_700_000;
const MINUTE: i64 = 60_000;
/// Five-minute candles in a day, 09:15 to 15:30.
const A_DAY: usize = 75;

static PYTHON: LazyLock<Sandbox> = LazyLock::new(|| {
    let folder = PathBuf::from(
        std::env::var_os("FLINTTRADE_SANDBOX_PYTHON").expect("FLINTTRADE_SANDBOX_PYTHON"),
    );
    let program = std::fs::read(folder.join("python.wasm")).expect("python.wasm");
    Sandbox::new(&program, Some(&folder.join("compiled")))
        .expect("Python loads")
        .with_library(&folder.join("library"))
});

/// Made-up prices that wander, the same each time.
fn candles(days: usize) -> Vec<Candle> {
    let mut seed: u64 = 42;
    let mut next = move |below: u64| {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        i64::try_from((seed >> 33) % below).expect("small")
    };
    let mut close = 50_000;
    let mut all = Vec::new();
    for day in 0..days {
        for number in 0..A_DAY {
            let minutes = i64::try_from(day * 24 * 60 + number * 5).expect("small");
            let open = close + next(41) - 20;
            close = open + next(301) - 150;
            let high = open.max(close) + next(60);
            let low = open.min(close) - next(60);
            let price = |paise| Decimal::new(paise, 2);
            all.push(Candle {
                open_time: time(MONDAY + minutes * MINUTE),
                close_time: time(MONDAY + (minutes + 5) * MINUTE),
                open: price(open),
                high: price(high),
                low: price(low),
                close: price(close),
                volume: Decimal::from(1000 + next(500)),
            });
        }
    }
    all
}

fn time(millis: i64) -> IstDateTime {
    IstDateTime::from_unix_millis(millis).expect("a time")
}

fn test_from(script: &str, candles: &[Candle], from: usize) -> Tested {
    test_with(script, candles, from, &[])
}

fn test_with(script: &str, candles: &[Candle], from: usize, others: &[Other]) -> Tested {
    let setup = Setup {
        symbol: "SBIN",
        exchange: "NSE",
        minutes: 5,
        candles,
        from,
        others,
    };
    let limits = Limits {
        time: Duration::from_secs(120),
        ..Limits::default()
    };
    flinttrade_script::test(&PYTHON, script, &setup, limits, &mut |_| ())
}

fn test(script: &str, candles: &[Candle]) -> Tested {
    test_from(script, candles, 20)
}

fn said(script: &str) -> String {
    let tested = test(script, &candles(1));
    assert_eq!(tested.how, How::Finished, "{}", tested.errors);
    tested.said.trim().to_owned()
}

fn average(closes: &[f64], span: f64) -> Vec<f64> {
    let weight = 2.0 / (span + 1.0);
    let mut last = closes[0];
    closes
        .iter()
        .map(|close| {
            last += weight * (close - last);
            last
        })
        .collect()
}

const CROSSOVER: &str = r#"
from openalgo import api
import pandas as pd
import threading
import time
from datetime import datetime, timedelta

client = api(api_key="a key", host="http://127.0.0.1:5000")
quantity = 3


def strategy():
    position = 0
    while True:
        try:
            end = datetime.now().strftime("%Y-%m-%d")
            start = (datetime.now() - timedelta(days=30)).strftime("%Y-%m-%d")
            df = client.history(symbol="SBIN", exchange="NSE", interval="5m",
                                start_date=start, end_date=end)
            fast = df["close"].ewm(span=5, adjust=False).mean()
            slow = df["close"].ewm(span=10, adjust=False).mean()
            above = fast > slow
            up = above.iloc[-2] and not above.iloc[-3]
            down = above.iloc[-3] and not above.iloc[-2]
            if up and position <= 0:
                position = quantity
            elif down and position >= 0:
                position = -quantity
            else:
                time.sleep(15)
                continue
            client.placesmartorder(strategy="Crossover", symbol="SBIN", exchange="NSE",
                                   action="BUY" if up else "SELL", price_type="MARKET",
                                   product="NRML", quantity=quantity, position_size=position)
        except Exception as error:
            print(f"Error: {error}")
        time.sleep(15)


if __name__ == "__main__":
    strategy()
"#;

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_script_that_never_ends_trades_as_it_would_have() {
    let candles = candles(3);
    let started = std::time::Instant::now();
    let tested = test(CROSSOVER, &candles);
    eprintln!("{} candles took {:?}", candles.len(), started.elapsed());
    assert_eq!(tested.how, How::Finished, "{}", tested.errors);
    assert_eq!(tested.said, "");

    let closes: Vec<f64> = candles
        .iter()
        .map(|candle| candle.close.to_string().parse().expect("a number"))
        .collect();
    let (fast, slow) = (average(&closes, 5.0), average(&closes, 10.0));
    let above = |i: usize| fast[i] > slow[i];
    // A cross on a finished candle trades as the next one opens.
    let turns: Vec<usize> = (20..candles.len())
        .filter(|&now| above(now - 1) != above(now - 2))
        .collect();
    let expected: Vec<_> = turns
        .windows(2)
        .map(|turn| {
            let side = if above(turn[0] - 1) {
                Side::Buy
            } else {
                Side::Sell
            };
            let [entry, exit] = [turn[0], turn[1]].map(|i| (candles[i].open_time, candles[i].open));
            (side, Decimal::from(3), entry, exit)
        })
        .collect();
    assert!(expected.len() > 5, "{}", expected.len());
    let found: Vec<_> = trades(&tested.updates)
        .iter()
        .map(|trade| {
            (
                trade.entry.side,
                trade.entry.units,
                (trade.entry.time, trade.entry.price),
                (trade.exit.time, trade.exit.price),
            )
        })
        .collect();
    assert_eq!(found, expected);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn the_clock_shows_the_time_of_the_test_everywhere() {
    let script = r#"
import calendar, logging, sys, time
import datetime as dt
from datetime import date, datetime
import pandas as pd
import pytz
from zoneinfo import ZoneInfo

print(datetime.now(), date.today(), dt.datetime.now(pytz.timezone("Asia/Kolkata")).time())
print(datetime.now(ZoneInfo("Asia/Kolkata")), datetime.utcnow(), pd.Timestamp.now())
print(time.strftime("%H:%M"), time.localtime().tm_min, int(time.time()))
print(isinstance(pd.Timestamp.now(), datetime), isinstance(datetime.now(), date))
logging.basicConfig(stream=sys.stdout, format="%(asctime)s %(message)s")
logging.warning("now")
time.sleep(90)
print(datetime.now().strftime("%H:%M:%S"))
time.sleep(600)
print(datetime.now().strftime("%H:%M:%S"))
"#;
    let expected = "\
2026-12-21 10:55:00 2026-12-21 10:55:00
2026-12-21 10:55:00+05:30 2026-12-21 05:25:00 2026-12-21 10:55:00
10:55 55 1797830700
True True
2026-12-21 10:55:00,000 now
10:56:30
11:06:30";
    assert_eq!(said(script), expected);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn larger_candles_and_quotes_hold_only_what_is_known() {
    let candles = candles(2);
    // Two candles into the second day's second quarter of an hour.
    let from = A_DAY + 5;
    let script = r#"
from openalgo import api
client = api(api_key="x")
for interval in ("5m", "15m", "D"):
    df = client.history(symbol="SBIN", exchange="NSE", interval=interval,
                        start_date="2026-12-21", end_date="2026-12-22")
    last = df.iloc[-1]
    print(len(df), df.index[-1], *(f"{last[c]:.2f}" for c in ("open", "high", "low", "close")))
quote = client.quotes(symbol="SBIN", exchange="NSE")["data"]
print(f"{quote['ltp']:.2f} {quote['open']:.2f} {quote['high']:.2f} {quote['prev_close']:.2f}")
print(",".join(df.columns), df.index.name)
"#;
    let tested = test_from(script, &candles, from);
    assert_eq!(tested.how, How::Finished, "{}", tested.errors);
    let known = |first: usize| {
        let past = &candles[first..from];
        let now = candles[from].open;
        let high = past.iter().map(|c| c.high).fold(now, Decimal::max);
        let low = past.iter().map(|c| c.low).fold(now, Decimal::min);
        let open = past.first().map_or(now, |c| c.open);
        format!("{open:.2} {high:.2} {low:.2} {now:.2}")
    };
    let now = candles[from].open;
    let high = candles[A_DAY..from]
        .iter()
        .map(|c| c.high)
        .fold(now, Decimal::max);
    let expected = format!(
        "{} 2026-12-22 09:40:00+05:30 {}\n\
         {} 2026-12-22 09:30:00+05:30 {}\n\
         2 2026-12-22 00:00:00 {}\n\
         {now:.2} {:.2} {high:.2} {:.2}\n\
         close,high,low,open,volume timestamp",
        from + 1,
        known(from),
        A_DAY / 3 + 2,
        known(A_DAY + 3),
        known(A_DAY),
        candles[A_DAY].open,
        candles[A_DAY - 1].close,
    );
    assert_eq!(tested.said.trim(), expected);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn every_kind_of_order_call_is_answered() {
    let script = r#"
from openalgo import api
import numpy as np
import time
client = api(api_key="x")
where = {"symbol": "SBIN", "exchange": "NSE", "product": "MIS"}
def held():
    return client.openposition(strategy="s", **where)["quantity"]
def smart(action, quantity, size):
    answer = client.placesmartorder(action=action, quantity=quantity, position_size=size, **where)
    return answer.get("message", "ordered") + " " + held()
print(client.placeorder(action="BUY", quantity=np.int64(10), **where), held())
print(smart("SELL", 10, 10), "|", smart("SELL", 10, 25), "|", smart("BUY", 10, -5))
print(smart("SELL", 10, 0), "|", smart("SELL", 10, 0))
print(client.placeorder(action="BUY", quantity=0, **where)["status"])
client.closeposition()
print(held(), client.positionbook()["data"])
first = client.placeorder(action="BUY", price_type="LIMIT", price=1.5, quantity=1, **where)["orderid"]
print(client.orderstatus(order_id=first)["data"]["order_status"])
print(client.modifyorder(order_id=first, action="BUY", quantity=2, price=2, **where)["status"])
print(client.orderstatus(order_id=first)["data"]["price"])
print(client.cancelorder(order_id=first)["status"], client.cancelorder(order_id=first)["status"])
client.placeorder(action="SELL", price_type="SL-M", trigger_price=1, quantity=1, **where)
print(client.cancelallorder()["canceled_orders"])
split = client.splitorder(action="BUY", quantity=25, splitsize=10, **where)
print([r["quantity"] for r in split["results"]], held(), client.positionbook()["data"][0]["quantity"])
basket = client.basketorder(orders=[dict(action="SELL", quantity=25, pricetype="MARKET", **where)])
print(basket["results"][0]["status"], held())
print(client.orderbook()["data"]["statistics"]["total_open_orders"], len(client.tradebook()["data"]))
"#;
    let expected = "\
{'orderid': '1', 'status': 'success'} 10
Positions Already Matched. No Action needed. 10 | ordered 25 | ordered -5
ordered 0 | ordered -10
error
0 []
open
success
2.0
success error
['8']
[10, 10, 5] 25 25
success 0
0 10";
    assert_eq!(said(script), expected);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn what_a_test_cannot_do_ends_it_even_when_errors_are_caught() {
    let candles = candles(1);
    for (script, reason) in [
        (
            "api(api_key='x').optionchain(underlying='NIFTY')",
            "optionchain",
        ),
        (
            "api(api_key='x').quotes(symbol='NIFTY', exchange='NSE_INDEX')",
            "NIFTY",
        ),
        (
            "api(api_key='x').history(symbol='SBIN', exchange='NSE', interval='1m', start_date='2026-12-21', end_date='2026-12-21')",
            "1m candles",
        ),
        (
            "api(api_key='x').placeorder(symbol='SBIN', exchange='NSE', action='BUY', stoploss=5)",
            "stoploss",
        ),
        (
            "api(api_key='x').depth(symbol='SBIN', exchange='NSE')",
            "depth",
        ),
        (
            "import urllib.request as r; r.urlopen('http://127.0.0.1:5000')",
            "internet",
        ),
        (
            "import subprocess; subprocess.run(['ls'])",
            "another program",
        ),
        ("import openalgo.backtest", "openalgo.backtest"),
        (
            "api(api_key='x').basketorder(orders=[{'symbol': 'SBIN'}])",
            "KeyError('exchange')",
        ),
    ] {
        let whole = format!(
            "from openalgo import api\nimport time\nwhile True:\n    try:\n        {script}\n    except BaseException as error:\n        print(error)\n    time.sleep(60)\n"
        );
        let tested = test(&whole, &candles);
        let How::NotPossible(why) = &tested.how else {
            panic!("{script}: {:?} {}", tested.how, tested.said);
        };
        assert!(why.contains(reason), "{script}: {why}");
    }
    let tested = test("import nosuchlibrary", &candles);
    assert!(matches!(tested.how, How::NotPossible(why) if why.contains("nosuchlibrary")));
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_script_that_fails_or_never_waits_says_so() {
    let candles = candles(1);
    let tested = test("print('before')\nx = 1 / 0", &candles);
    assert_eq!(tested.how, How::Failed);
    assert_eq!(tested.said.trim(), "before");
    assert!(tested.errors.contains("line 2"), "{}", tested.errors);
    assert!(tested.errors.contains("ZeroDivisionError"));

    let never_waits =
        "from openalgo import api\nc = api(api_key='x')\nwhile True: c.positionbook()";
    let tested = test(never_waits, &candles);
    assert!(matches!(tested.how, How::NotPossible(why) if why.contains("wait")));

    assert_eq!(test("raise SystemExit", &candles).how, How::Finished);
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_stop_and_a_target_are_followed_between_the_scripts_looks() {
    let candles = candles(2);
    let script = r#"
from openalgo import api
import time
client = api(api_key="x")
where = {"symbol": "SBIN", "exchange": "NSE", "product": "NRML", "quantity": 1}
client.placeorder(action="BUY", **where)
price = client.quotes(symbol="SBIN", exchange="NSE")["data"]["ltp"]
stop = client.placeorder(action="SELL", price_type="SL-M", trigger_price=price - 2, **where)
while client.orderstatus(order_id=stop["orderid"])["data"]["order_status"] != "complete":
    time.sleep(300)
"#;
    let tested = test(script, &candles);
    assert_eq!(tested.how, How::Finished, "{}", tested.errors);
    let stop = candles[20].open - Decimal::from(2);
    let hit = candles[20..]
        .iter()
        .find(|candle| candle.low <= stop)
        .expect("the price falls that far");
    let found = trades(&tested.updates);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].exit.reason, FillReason::Stop);
    assert_eq!(found[0].exit.time, hit.open_time);
    assert_eq!(found[0].exit.price, stop.min(hit.open));
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn the_same_test_in_a_process_of_its_own_gives_the_same_result() {
    use std::{
        process::Command,
        sync::atomic::{AtomicBool, AtomicUsize},
    };
    let wheels = ["FLINTTRADE_SANDBOX_WHEEL", "FLINTTRADE_SANDBOX_INDICATORS"];
    let [Some(wheel), Some(indicators)] = wheels.map(std::env::var_os) else {
        eprintln!("skipped: {wheels:?} are not both set");
        return;
    };
    let folder = tempfile::tempdir().expect("a folder");
    let python =
        flinttrade_script::Python::new(folder.path(), flinttrade_script::Python::DOWNLOADS);
    let wheels = [PathBuf::from(wheel), PathBuf::from(indicators)];
    python.install([&wheels[0], &wheels[1]]).expect("installed");
    let candles = candles(2);
    let setup = Setup {
        symbol: "SBIN",
        exchange: "NSE",
        minutes: 5,
        candles: &candles,
        from: 20,
        others: &[],
    };
    let done = AtomicUsize::new(0);
    let apart = flinttrade_script::test_apart(
        Command::new(env!("CARGO_BIN_EXE_flinttrade-script")),
        &python,
        CROSSOVER,
        &setup,
        flinttrade_script::Times::default(),
        &AtomicBool::new(false),
        &done,
    );
    assert_eq!(done.into_inner(), 100);
    assert_eq!(apart.expect("a result"), test(CROSSOVER, &candles));
}

/// Another symbol at the same times, at twice the prices.
fn another(candles: &[Candle]) -> Vec<Other> {
    let twice = |candle: &Candle| Candle {
        open: candle.open * Decimal::TWO,
        high: candle.high * Decimal::TWO,
        low: candle.low * Decimal::TWO,
        close: candle.close * Decimal::TWO,
        ..candle.clone()
    };
    vec![Other {
        symbol: "ITC".to_owned(),
        exchange: "NSE".to_owned(),
        candles: candles.iter().map(twice).collect(),
    }]
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn a_script_can_follow_several_symbols() {
    let script = r#"
from openalgo import api
import time
client = api(api_key="x")
names = ["SBIN", "ITC"]
for name in names:
    df = client.history(symbol=name, exchange="NSE", interval="5m",
                        start_date="2026-12-21", end_date="2026-12-21")
    print(name, len(df), round(df["open"].iloc[-1], 2))
    client.placeorder(symbol=name, exchange="NSE", action="BUY", quantity=1, product="NRML")
both = client.multiquotes(symbols=[{"symbol": n, "exchange": "NSE"} for n in names])["results"]
print([round(one["data"]["ltp"], 2) for one in both])
print([(p["symbol"], p["quantity"]) for p in client.positionbook()["data"]])
time.sleep(600)
client.closeposition()
print(client.positionbook()["data"], [o["symbol"] for o in client.orderbook()["data"]["orders"]])
client.quotes(symbol="TCS", exchange="NSE")
"#;
    let candles = candles(1);
    let tested = test_with(script, &candles, 20, &another(&candles));
    let open = candles[20].open;
    let expected = format!(
        "SBIN 21 {0}\nITC 21 {1}\n[{0}, {1}]\n[('SBIN', '1'), ('ITC', '1')]\n[] ['SBIN', 'ITC', 'SBIN', 'ITC']",
        open.normalize(),
        (open * Decimal::TWO).normalize(),
    );
    assert_eq!(tested.said.trim(), expected, "{}", tested.errors);
    assert_eq!(tested.needed, Some(("TCS".to_owned(), "NSE".to_owned())));
}

/// What many OpenAlgo scripts are like: one thread looks for entries, and
/// another follows live prices and gets out at a stop or a target.
const STREAM: &str = r#"
from openalgo import api
import threading
import time
from datetime import datetime

client = api(api_key="x", host="http://127.0.0.1:5000", ws_url="ws://127.0.0.1:8765")
INSTRUMENTS = [{"symbol": "SBIN", "exchange": "NSE"}]


class Bot:
    def __init__(self):
        self.position = 0
        self.price = None
        self.entry = 0
        self.leaving = False
        self.lock = threading.Lock()
        self.stop = threading.Event()

    def order(self, action):
        return client.placeorder(strategy="Bot", symbol="SBIN", exchange="NSE", action=action,
                                 price_type="MARKET", product="NRML", quantity=1)

    def on_price(self, data):
        self.price = float(data["data"]["ltp"])
        if self.position and not self.leaving:
            if self.price <= self.entry - 1 or self.price >= self.entry + 1.5:
                self.leaving = True
                threading.Thread(target=self.leave, args=("out",)).start()

    def leave(self, why):
        with self.lock:
            self.order("SELL")
            self.position = 0
            self.leaving = False

    def follow(self):
        client.connect()
        client.subscribe_ltp(INSTRUMENTS, on_data_received=self.on_price)
        while not self.stop.is_set():
            time.sleep(1)
        client.disconnect()

    def look(self):
        while not self.stop.is_set():
            minute = datetime.now().minute
            if self.position == 0 and not self.leaving and minute % 15 == 0:
                with self.lock:
                    self.order("BUY")
                    self.entry = client.quotes(symbol="SBIN", exchange="NSE")["data"]["ltp"]
                    self.position = 1
            self.stop.wait(timeout=60)

    def run(self):
        threads = [threading.Thread(target=self.follow, daemon=True), threading.Thread(target=self.look, daemon=True)]
        for thread in threads:
            thread.start()
            time.sleep(2)
        try:
            while True:
                time.sleep(1)
        except KeyboardInterrupt:
            self.stop.set()


if __name__ == "__main__":
    Bot().run()
"#;

#[test]
#[ignore = "needs Python for WebAssembly"]
fn threads_and_live_prices_work_together() {
    let candles = candles(2);
    let started = std::time::Instant::now();
    let tested = test(STREAM, &candles);
    eprintln!("{} candles took {:?}", candles.len(), started.elapsed());
    assert_eq!(tested.how, How::Finished, "{}", tested.errors);
    assert_eq!(tested.errors, "");
    let found = trades(&tested.updates);
    assert!(found.len() > 10, "{}", found.len());
    let (mut lost, mut won) = (0, 0);
    for trade in &found {
        let entry = candles
            .iter()
            .find(|candle| candle.open_time == trade.entry.time)
            .expect("a candle");
        assert!(entry.low <= trade.entry.price && trade.entry.price <= entry.high);
        let gained = trade.exit.price - trade.entry.price;
        // The prices come in steps of a half thousandth, and a night can
        // jump further.
        if gained < Decimal::ZERO {
            lost += 1;
            assert!(gained <= Decimal::NEGATIVE_ONE, "{gained}");
        } else {
            won += 1;
            assert!(gained >= Decimal::new(15, 1), "{gained}");
        }
    }
    assert!(lost > 0 && won > 0, "{lost} {won}");
    assert!(tested.notes.iter().any(|note| note.contains("hurt")));
    assert_eq!(test(STREAM, &candles), tested, "each run is the same");
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn everything_that_waits_goes_on_at_its_time() {
    let script = r#"
import queue, threading, time
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import datetime
from functools import partial, wraps

at = lambda: datetime.now().strftime("%M:%S")
jobs = queue.Queue()
lock = threading.RLock()
ready = threading.Condition()
count = 0

def retried(call):
    @wraps(call)
    def inner(*args, **options):
        time.sleep(1)
        return call(*args, **options)
    return inner

@retried
def note(what, *, end=""):
    print(at(), what + end)

def work(name):
    global count
    while True:
        job = jobs.get()
        if job is None:
            break
        with lock:
            time.sleep(job)
            count += 1
            note(f"{name} did {job}", end="!")
        jobs.task_done()

class Waiter(threading.Thread):
    def __init__(self, seconds):
        super().__init__(name="waiter", daemon=True)
        self.seconds = seconds
    def run(self):
        with ready:
            told = ready.wait(self.seconds)
        print(at(), self.name, told, threading.current_thread() is self)

def slow(n):
    time.sleep(n)
    if n == 3:
        raise ValueError(n)
    return n * n

workers = [threading.Thread(target=partial(work, f"w{i}"), args=()) for i in range(2)]
for w in workers: w.start()
for job in (5, 3, None, None): jobs.put(job)
Waiter(4).start()
Waiter(40).start()
threading.Timer(2, print, ["timer"]).start()
[w.join() for w in workers]
print(at(), "all done", count)
with ready: ready.notify_all()
with ThreadPoolExecutor(max_workers=2) as pool:
    futures = {pool.submit(slow, n): n for n in (4, 3, 1)}
    for future in as_completed(futures):
        try:
            print(at(), future.result())
        except ValueError as error:
            print(at(), "failed", error)
print(at(), sorted(ThreadPoolExecutor(2).map(slow, [2, 1])), threading.active_count())
print(lock.acquire(timeout=1), threading.Event().wait(1), at())
def gen():
    for n in range(2):
        time.sleep(1)
        yield n
print(list(gen()), sum(slow(1) for _ in range(2)), at())
def broken(): raise KeyError("oops")
t = threading.Thread(target=broken); t.start(); t.join()
"#;
    let tested = test(script, &candles(1));
    let expected = "\
timer
55:04 waiter False True
55:06 w0 did 5!
55:10 w1 did 3!
55:10 all done 2
55:10 waiter True True
55:13 failed 3
55:14 16
55:14 1
55:14 [1, 4] 1
True False 55:17
[0, 1] 2 55:21";
    assert_eq!(tested.said.trim(), expected, "{}", tested.errors);
    assert_eq!(tested.how, How::Finished);
    assert!(
        tested.errors.contains("KeyError: 'oops'"),
        "{}",
        tested.errors
    );
}

#[test]
#[ignore = "needs Python for WebAssembly"]
fn every_indicator_of_openalgo_gives_what_its_compiled_core_gives() {
    let found = said(include_str!("indicators.py"));
    let expected = include_str!("indicators.txt");
    let numbers = |line: &str| -> Vec<f64> {
        let words = line.split([' ', '|']).skip(1);
        words.filter_map(|word| word.parse().ok()).collect()
    };
    assert_eq!(found.lines().count(), expected.lines().count());
    for (found, expected) in found.lines().zip(expected.lines()) {
        let (ours, theirs) = (numbers(found), numbers(expected));
        let is_near = |(a, b): (&f64, &f64)| {
            (a.is_nan() && b.is_nan()) || (a - b).abs() <= 1e-4 + b.abs() * 1e-9
        };
        assert!(
            ours.len() == theirs.len() && ours.iter().zip(&theirs).all(is_near),
            "ours:   {found}\ntheirs: {expected}"
        );
    }
}
