//! The daily instrument file, read into shares, futures and options.
#![allow(clippy::unwrap_used, reason = "tests")]

use flinttrade_feed::listed::{FOUND_MOST, Listed, Share, find};
use serde_json::{Value, json};
use time::Date;
use time::macros::{date, datetime};

fn equity(exchange: &str, symbol: &str, name: &str, isin: &str, key: &str) -> Value {
    json!({
        "segment": format!("{exchange}_EQ"), "exchange": exchange, "isin": isin, "name": name,
        "instrument_type": "EQ", "instrument_key": format!("{exchange}_EQ|{key}"),
        "lot_size": 1, "trading_symbol": symbol, "security_type": "NORMAL",
    })
}

fn contract(kind: &str, token: u32, on: (&str, &str), expiry: Date, strike: f64) -> Value {
    json!({
        "segment": "NSE_FO", "instrument_type": kind, "instrument_key": format!("NSE_FO|{token}"),
        "underlying_symbol": on.0, "underlying_key": on.1, "lot_size": 65,
        "expiry": expiry.with_time(datetime!(2026-12-29 18:29:59).time()).assume_utc().unix_timestamp() * 1000,
        "strike_price": strike,
    })
}

fn read(rows: &[Value]) -> Option<Listed> {
    Listed::from_upstox(serde_json::to_string(rows).unwrap().as_bytes())
}

fn nse() -> Listed {
    read(&[
        equity(
            "NSE",
            "RELIANCE",
            "RELIANCE INDUSTRIES LTD",
            "INE002A01018",
            "INE002A01018",
        ),
        equity(
            "NSE",
            "RELINFRA",
            "RELIANCE INFRASTRUCTU LTD",
            "INE036A01016",
            "INE036A01016",
        ),
        equity(
            "NSE",
            "M&M",
            "MAHINDRA & MAHINDRA LTD",
            "INE101A01026",
            "INE101A01026",
        ),
        equity(
            "NSE",
            "TATASTEEL",
            "TATA STEEL LIMITED",
            "INE081A01020",
            "INE081A01020",
        ),
        equity(
            "NSE",
            "TATAMOTORS",
            "TATA MOTORS LIMITED",
            "INE155A01022",
            "INE155A01022",
        ),
        equity(
            "NSE",
            "NIFTYBEES",
            "NIP IND ETF NIFTY BEES",
            "INF204KB14I2",
            "INF204KB14I2",
        ),
        equity(
            "NSE",
            "EMBASSY",
            "EMBASSY OFFICE PARKS REIT",
            "INE041025011",
            "INE041025011",
        ),
        // Not shares: a company's bond, a government bond, rights, a test.
        equity(
            "NSE",
            "RELBOND",
            "RELIANCE NCD",
            "INE002A07018",
            "INE002A07018",
        ),
        equity("NSE", "GS2030", "GOI LOAN", "IN0020200070", "IN0020200070"),
        equity(
            "NSE",
            "RELRE",
            "RELIANCE RE",
            "INE002A20018",
            "INE002A20018",
        ),
        equity("NSE", "011NSETEST", "TEST", "INE999A01018", "INE999A01018"),
        json!({"segment": "NSE_EQ", "trading_symbol": 7}),
    ])
    .unwrap()
}

fn codes(found: &[&Share]) -> Vec<String> {
    found.iter().map(|share| share.symbol.clone()).collect()
}

#[test]
fn names_a_share_by_its_code_in_any_case() {
    let listed = nse();
    let share = listed.share(" reliance").unwrap();
    assert_eq!(share.company, "RELIANCE INDUSTRIES LTD");
    assert_eq!(share.instrument.to_string(), "NSE:INE002A01018");
    assert!(listed.share("M&M").is_some());
    for traded_alike in ["NIFTYBEES", "EMBASSY"] {
        assert!(listed.share(traded_alike).is_some(), "{traded_alike}");
    }
    for not_a_share in ["RELBOND", "GS2030", "RELRE", "011NSETEST", "RELIANC", ""] {
        assert!(listed.share(not_a_share).is_none(), "{not_a_share}");
    }
}

#[test]
fn finds_the_best_match_first() {
    let nse = nse();
    let bse = read(&[equity(
        "BSE",
        "RELIANCE",
        "RELIANCE INDUSTRIES LTD.",
        "INE002A01018",
        "INE002A01018",
    )])
    .unwrap();
    let found = find([&nse, &bse], "reliance");
    let ids: Vec<_> = found.iter().map(|s| s.instrument.to_string()).collect();
    assert_eq!(
        ids,
        ["NSE:INE002A01018", "BSE:INE002A01018", "NSE:INE036A01016"]
    );
    assert_eq!(codes(&find([&nse], "tata mo")), ["TATAMOTORS"]);
    assert_eq!(codes(&find([&nse], "steel tata")), ["TATASTEEL"]);
    assert_eq!(codes(&find([&nse], "mahindra")), ["M&M"]);
    assert_eq!(codes(&find([&nse], "bees")), ["NIFTYBEES"]);
    // An ISIN finds its own share, on each exchange that lists it.
    let isin = found[0].instrument.token().to_lowercase();
    assert_eq!(codes(&find([&nse], &isin)), codes(&found[..1]));
    assert!(find([&nse], "zzz").is_empty());
    assert!(find([&nse], "  ").is_empty());
}

#[test]
fn a_search_gives_a_short_list() {
    let many: Vec<Value> = (0..60)
        .map(|n| {
            let isin = format!("INE{n:03}A01018");
            equity("NSE", &format!("AB{n}"), "AB LTD", &isin, &isin)
        })
        .collect();
    assert_eq!(find([&read(&many).unwrap()], "ab").len(), FOUND_MOST);
}

#[test]
fn gives_the_nearest_future_and_expiry_of_an_index_or_a_share() {
    let nifty = ("NIFTY", "NSE_INDEX|Nifty 50");
    let itc = ("ITC", "NSE_EQ|INE154A01025");
    let (week, month, next) = (
        date!(2026 - 12 - 22),
        date!(2026 - 12 - 29),
        date!(2027 - 01 - 26),
    );
    let listed = read(&[
        equity("NSE", "ITC", "ITC LTD", "INE154A01025", "INE154A01025"),
        contract("FUT", 2, nifty, next, 0.0),
        contract("FUT", 1, nifty, month, 0.0),
        contract("PE", 11, nifty, week, 26000.0),
        contract("CE", 10, nifty, week, 26000.0),
        contract("CE", 12, nifty, week, 25950.0),
        contract("CE", 13, nifty, month, 26000.0),
        contract("FUT", 20, itc, month, 0.0),
        contract("CE", 21, itc, month, 262.5),
        contract("CE", 22, itc, month, 0.0),
        json!({"segment": "NSE_FO", "instrument_type": "CE", "underlying_symbol": "ITC"}),
    ])
    .unwrap();
    let index = listed.underlying("nifty").unwrap();
    assert_eq!(index.spot.to_string(), "NSE_INDEX:Nifty 50");
    // An expiry day still trades.
    let (future, expiry, options) = index.contracts(week, None).unwrap();
    assert_eq!(
        (future.instrument.to_string().as_str(), future.lot_size),
        ("NFO:1", 65)
    );
    assert_eq!((expiry, options.lot_size), (week, 65));
    let ids: Vec<_> = options
        .contracts
        .iter()
        .map(|c| c.instrument.token())
        .collect();
    assert_eq!(ids, ["12", "10", "11"]);
    assert_eq!(
        index.contracts(date!(2026 - 12 - 23), None).unwrap().1,
        month
    );
    assert!(index.contracts(date!(2027 - 01 - 01), None).is_none());

    let share = listed.underlying("ITC").unwrap();
    assert_eq!(share.spot, listed.share("ITC").unwrap().instrument);
    let (_, _, options) = share.contracts(week, None).unwrap();
    assert_eq!(options.contracts.len(), 1);
    assert_eq!(options.contracts[0].strike.to_string(), "262.5");
    assert!(listed.underlying("RELIANCE").is_none());

    let name = |id: &str| listed.contract_name(&id.parse().unwrap());
    assert_eq!(name("NFO:20").unwrap(), "NFO:ITC:2026-12-29:FUT");
    assert_eq!(name("NFO:21").unwrap(), "NFO:ITC:2026-12-29:262.5:CE");
    assert_eq!(name("NFO:99"), None);
}

#[test]
fn reads_each_price_step_in_rupees_from_the_files_paise() {
    let itc = ("ITC", "NSE_EQ|INE154A01025");
    let day = date!(2026 - 12 - 29);
    let stepped = |mut row: Value, step: Value| {
        row["tick_size"] = step;
        row
    };
    let share = |symbol: &str, isin: &str| equity("NSE", symbol, symbol, isin, isin);
    let listed = read(&[
        stepped(share("ITC", "INE154A01025"), json!(5.0)),
        stepped(share("MRF", "INE883A01011"), json!(500)),
        stepped(share("ZERO", "INE000A01011"), json!(0.0)),
        stepped(share("TEXT", "INE001A01011"), json!("5.0")),
        share("NONE", "INE002B01011"),
        stepped(contract("FUT", 1, itc, day, 0.0), json!(10.0)),
        stepped(contract("CE", 2, itc, day, 262.5), json!(5)),
        contract("PE", 3, itc, day, 262.5),
    ])
    .unwrap();
    let of = |id: &str| listed.price_step(&id.parse().unwrap());
    let rupees = |text: &str| text.parse::<flinttrade_core::Decimal>().unwrap();
    assert_eq!(of("NSE:INE883A01011").unwrap(), rupees("5"));
    assert_eq!(of("NFO:1").unwrap(), rupees("0.1"));
    assert_eq!(of("NFO:2").unwrap(), rupees("0.05"));
    assert_eq!((of("NFO:3"), of("NSE:INE999A01011")), (None, None));
    let text = |step: Option<flinttrade_core::Decimal>| step.map(|step| step.to_string());
    for (symbol, step) in [
        ("ITC", Some("0.05")),
        ("MRF", Some("5")),
        ("ZERO", None),
        ("TEXT", None),
        ("NONE", None),
    ] {
        let read = text(listed.share(symbol).unwrap().price_step);
        assert_eq!(read.as_deref(), step, "{symbol}");
    }
    let (future, _, options) = listed
        .underlying("ITC")
        .unwrap()
        .contracts(day, None)
        .unwrap();
    assert_eq!(text(future.price_step).as_deref(), Some("0.1"));
    let steps: Vec<_> = options
        .contracts
        .iter()
        .map(|c| text(c.price_step))
        .collect();
    assert_eq!(steps, [Some("0.05".to_owned()), None]);
}

#[test]
fn a_share_is_told_from_a_warrant_or_part_paid_share_of_its_symbol() {
    let row = |series: &str, isin: &str| {
        let mut row = equity("NSE", "MOTHERSON", "SAMVARDHANA MOTHERSON", isin, isin);
        row["instrument_type"] = json!(series);
        row
    };
    let (own, other) = (row("EQ", "INE775A01035"), row("D1", "INE775A01043"));
    for rows in [[own.clone(), other.clone()], [other.clone(), own]] {
        let listed = read(&rows).unwrap();
        let share = listed.share("MOTHERSON").unwrap();
        assert_eq!(share.instrument.to_string(), "NSE:INE775A01035");
        assert_eq!(find([&listed], "motherson").len(), 1, "found once");
    }
    // One in another series alone, as a share moved to BE is, still counts.
    let alone = read(&[other]).unwrap();
    assert!(alone.share("MOTHERSON").is_some());
}

#[test]
fn a_file_that_says_nothing_is_refused() {
    assert!(Listed::from_upstox(b"<html>").is_none());
    assert!(Listed::from_upstox(b"[]").is_none());
    assert!(read(&[json!({"segment": "MCX_FO"})]).is_none());
}

#[test]
fn a_commoditys_own_price_is_its_nearest_future() {
    let mcx = |kind: &str, token: u32, name: &str, expiry: Date, strike: f64| {
        let mut row = contract(kind, token, (name, "MCX_COM|1"), expiry, strike);
        row["segment"] = json!("MCX_FO");
        row["instrument_key"] = json!(format!("MCX_FO|{token}"));
        // The file's own count, whose unit is not known.
        row["lot_size"] = json!(1);
        row
    };
    let listed = read(&[
        mcx("FUT", 2, "GOLD", date!(2027 - 04 - 05), 0.0),
        mcx("FUT", 1, "GOLD", date!(2027 - 02 - 05), 0.0),
        mcx("CE", 3, "GOLD", date!(2027 - 01 - 28), 140_000.0),
        mcx("FUT", 4, "CARDAMOM", date!(2027 - 01 - 15), 0.0),
    ])
    .unwrap();
    let gold = listed.underlying("GOLD").unwrap();
    assert_eq!(gold.spot.to_string(), "MCX:1");
    assert_eq!(gold.futures[0].lot_size, 100);
    let (future, day, options) = gold.contracts(date!(2026 - 12 - 30), None).unwrap();
    assert_eq!(future.instrument.to_string(), "MCX:1");
    assert_eq!(day, date!(2027 - 01 - 28));
    assert_eq!(options.lot_size, 100);
    // Its size is not known here.
    assert!(listed.underlying("CARDAMOM").is_none());
    assert_eq!(
        read(&[mcx("FUT", 4, "CARDAMOM", date!(2027 - 01 - 15), 0.0)]),
        None
    );
}

#[test]
fn a_currencys_contracts_are_read_from_nses_file() {
    let currency = |kind: &str, token: u32, name: &str, strike: f64| {
        let day = date!(2027 - 01 - 27);
        let mut row = contract(kind, token, (name, "NSE_COM|1"), day, strike);
        row["segment"] = json!("NCD_FO");
        row["instrument_key"] = json!(format!("NCD_FO|{token}"));
        row["lot_size"] = json!(1);
        row
    };
    let listed = read(&[
        currency("FUT", 1, "USDINR", 0.0),
        currency("PE", 2, "USDINR", 93.25),
        currency("FUT", 3, "EURUSD", 0.0),
    ])
    .unwrap();
    let dollar = listed.underlying("USDINR").unwrap();
    assert_eq!(dollar.spot.to_string(), "CDS:1");
    assert_eq!(dollar.futures[0].lot_size, 1_000);
    let (_, _, options) = dollar.contracts(date!(2026 - 12 - 30), None).unwrap();
    assert_eq!(options.lot_size, 1_000);
    let step = options.contracts[0].price_step;
    assert_eq!(step.map(|step| step.to_string()).as_deref(), Some("0.0025"));
    // Not priced in rupees.
    assert!(listed.underlying("EURUSD").is_none());
}

#[test]
fn an_option_is_found_with_what_it_is_on_and_the_others_of_its_day() {
    let nifty = ("NIFTY", "NSE_INDEX|Nifty 50");
    let (near, far) = (date!(2026 - 12 - 29), date!(2027 - 01 - 26));
    let mut rows = vec![
        equity(
            "NSE",
            "RELIANCE",
            "RELIANCE",
            "INE002A01018",
            "INE002A01018",
        ),
        contract("FUT", 1, nifty, near, 0.0),
        contract("CE", 2, nifty, near, 26_000.0),
        contract("PE", 3, nifty, near, 26_000.0),
        contract("CE", 4, nifty, far, 26_000.0),
    ];
    let listed = read(&rows).unwrap();
    let (on, expiry, options) = listed.chain(&"NFO:3".parse().unwrap()).unwrap();
    assert_eq!(
        (on.to_string().as_str(), expiry),
        ("NSE_INDEX:Nifty 50", near)
    );
    let ids: Vec<String> = options
        .contracts
        .iter()
        .map(|o| o.instrument.to_string())
        .collect();
    assert_eq!(ids, ["NFO:2", "NFO:3"]);
    assert!(
        listed.chain(&"NFO:1".parse().unwrap()).is_none(),
        "a future"
    );

    // A gold option is on the future that is still trading when it expires.
    rows = [
        ("FUT", 1, near),
        ("FUT", 2, far),
        ("CE", 3, date!(2027 - 01 - 20)),
    ]
    .into_iter()
    .map(|(kind, token, expiry)| {
        let mut row = contract(kind, token, ("GOLD", "MCX_COM|1"), expiry, 130_000.0);
        row["segment"] = json!("MCX_FO");
        row["instrument_key"] = json!(format!("MCX_FO|{token}"));
        row
    })
    .collect();
    let listed = read(&rows).unwrap();
    let (on, ..) = listed.chain(&"MCX:3".parse().unwrap()).unwrap();
    assert_eq!(on.to_string(), "MCX:2");
}
