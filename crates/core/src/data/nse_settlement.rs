//! Each future's and option's settlement price, from NSE's daily
//! `BhavCopy_NSE_FO_0_0_0_YYYYMMDD_F_0000.csv` and BSE's
//! `BhavCopy_BSE_FO_0_0_0_YYYYMMDD_F_0000.CSV`, which have the same columns.
//!
//! The exchange settles a day on this price, which for an option is often
//! not its close and is there also when it did not trade.
//!
//! On its last day an option's figure in the file is something else: the
//! final level of the index or share. The option's own price is then what it
//! is worth at that level, worked out here.

use time::Date;
use time::format_description::well_known::Iso8601;

use crate::Decimal;
use crate::codes::Exchange;
use crate::orders::nse_daily::{DailyFault, DailyFileError, fields, lines, refuse};

/// The columns read, by the names the exchanges give them.
const COLUMNS: [&str; 10] = [
    "Src",
    "TradDt",
    "FinInstrmTp",
    "TckrSymb",
    "FininstrmActlXpryDt",
    "StrkPric",
    "OptnTp",
    "UndrlygPric",
    "SttlmPric",
    "NewBrdLotQty",
];

/// One contract's settlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settlement {
    /// Its lasting name, as the price history has it:
    /// `NFO:NIFTY:2026-12-29:26000:CE`, or `:FUT` after the expiry.
    pub contract: String,
    /// The settlement price; on an option's last day, what it is worth at
    /// the final level.
    pub price: Decimal,
    /// How many units one lot was that day.
    pub lot: u32,
    /// The level the contract was finally settled at, on its last day.
    pub final_level: Option<Decimal>,
    /// The price of the index or share it is on; `None` when not given.
    pub underlying: Option<Decimal>,
}

/// Reads the file of `exchange` ([`Exchange::Bfo`] for BSE's, NSE's for any
/// other): the day it is of, and every contract's settlement.
///
/// # Errors
///
/// A [`DailyFileError`] naming the first line that does not fit. A file with
/// two days in it, of the other exchange, or with a kind of contract not
/// known, does not.
pub fn from_exchange(
    text: &str,
    exchange: Exchange,
) -> Result<(Date, Vec<Settlement>), DailyFileError> {
    let (source, market) = match exchange {
        Exchange::Bfo => ("BSE", "BFO"),
        _ => ("NSE", "NFO"),
    };
    let mut rows = lines(text);
    let (mut last, header) = rows.next().ok_or(refuse(DailyFault::BadHeader, 1))?;
    let header = fields(header);
    let mut at = [0; COLUMNS.len()];
    for (place, name) in at.iter_mut().zip(COLUMNS) {
        *place = header
            .iter()
            .position(|found| *found == name)
            .ok_or(refuse(DailyFault::BadHeader, last))?;
    }
    let mut day = None;
    let mut found = Vec::new();
    for (number, line) in rows {
        last = number;
        let bad = refuse(DailyFault::BadRow, number);
        let fields = fields(line);
        if fields.len() != header.len() {
            return Err(bad);
        }
        let [
            src,
            on,
            kind,
            symbol,
            expiry,
            strike,
            side,
            underlying,
            price,
            lot,
        ] = at.map(|column| fields[column]);
        let date = |text| Date::parse(text, &Iso8601::DATE).map_err(|_| bad);
        let number = |text: &str| {
            text.parse::<Decimal>()
                .ok()
                .filter(|value| *value >= Decimal::ZERO)
                .ok_or(bad)
        };
        let on = date(on)?;
        if src != source || symbol.is_empty() || *day.get_or_insert(on) != on {
            return Err(bad);
        }
        let expiry = date(expiry)?;
        let figure = number(price)?;
        let final_level = (expiry == on).then_some(figure);
        let (terms, price) = match (kind, side) {
            ("STF" | "IDF", "") => ("FUT".to_owned(), figure),
            ("STO" | "IDO", "CE" | "PE") => {
                let strike = number(strike)?.normalize();
                let worth = |level: Decimal| {
                    let over = if side == "CE" {
                        level.checked_sub(strike)
                    } else {
                        strike.checked_sub(level)
                    };
                    over.map(|over| over.max(Decimal::ZERO)).ok_or(bad)
                };
                let price = final_level.map_or(Ok(figure), worth)?;
                (format!("{strike}:{side}"), price)
            }
            _ => return Err(bad),
        };
        found.push(Settlement {
            contract: format!("{market}:{}:{expiry}:{terms}", symbol.to_ascii_uppercase()),
            price,
            lot: lot.parse().ok().filter(|lot| *lot > 0).ok_or(bad)?,
            final_level,
            underlying: match underlying {
                "" => None,
                price => Some(number(price)?),
            },
        });
    }
    let day = day.ok_or(refuse(DailyFault::NoRows, last))?;
    Ok((day, found))
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    const HEAD: &str = "TradDt,BizDt,Sgmt,Src,FinInstrmTp,FinInstrmId,ISIN,TckrSymb,SctySrs,XpryDt,FininstrmActlXpryDt,StrkPric,OptnTp,FinInstrmNm,OpnPric,HghPric,LwPric,ClsPric,LastPric,PrvsClsgPric,UndrlygPric,SttlmPric,OpnIntrst,ChngInOpnIntrst,TtlTradgVol,TtlTrfVal,TtlNbOfTxsExctd,SsnId,NewBrdLotQty,Rmks,Rsvd1,Rsvd2,Rsvd3,Rsvd4";
    const OPTION: &str = "2026-12-28,2026-12-28,FO,NSE,STO,70696,,ABCAPITAL,,2026-12-29,2026-12-29,340.00,CE,ABCAPITAL26DEC340CE,0.00,0.00,0.00,54.90,0.00,54.90,405.15,65.21,0,0,0,0.00,0,F1,1550,,,,,";
    const FUTURE: &str = "2026-12-28,2026-12-28,FO,NSE,STF,58917,,BANDHANBNK,,2026-12-29,2026-12-29,,,BANDHANBNK26DECFUT,152.50,152.50,149.23,149.89,150.13,152.57,150.49,149.89,60231600,-15847200,4926,2669248260.00,3153,F1,3600,,,,,";

    fn from_nse(text: &str) -> Result<(Date, Vec<Settlement>), DailyFileError> {
        from_exchange(text, Exchange::Nfo)
    }

    fn file(rows: &[&str]) -> String {
        format!("{HEAD}\n{}\n", rows.join("\n"))
    }

    #[test]
    fn a_contract_is_named_by_its_terms_and_has_its_settlement_not_its_close() {
        let half = OPTION.replace("340.00", "262.50");
        let (day, rows) = from_nse(&file(&[OPTION, FUTURE, &half])).expect("reads");
        assert_eq!(day, date!(2026 - 12 - 28));
        assert_eq!(rows[0].contract, "NFO:ABCAPITAL:2026-12-29:340:CE");
        assert_eq!(rows[0].price.to_string(), "65.21");
        assert_eq!((rows[0].lot, rows[1].lot), (1550, 3600));
        assert_eq!(rows[0].underlying, Some("405.15".parse().expect("price")));
        assert_eq!(rows[1].contract, "NFO:BANDHANBNK:2026-12-29:FUT");
        assert_eq!(rows[2].contract, "NFO:ABCAPITAL:2026-12-29:262.5:CE");
    }

    #[test]
    fn a_bse_file_names_its_contracts_as_bses() {
        let sensex = OPTION
            .replace("FO,NSE", "FO,BSE")
            .replace("STO", "IDO")
            .replace("ABCAPITAL", "SENSEX")
            .replace("340.00", "85000.00");
        let (_, rows) = from_exchange(&file(&[&sensex]), Exchange::Bfo).expect("reads");
        assert_eq!(rows[0].contract, "BFO:SENSEX:2026-12-29:85000:CE");
        // Neither exchange's file is ever taken for the other's.
        for (row, exchange) in [(sensex.as_str(), Exchange::Nfo), (OPTION, Exchange::Bfo)] {
            let error = from_exchange(&file(&[row]), exchange).expect_err("refused");
            assert_eq!((error.fault, error.line), (DailyFault::BadRow, 2));
        }
    }

    #[test]
    fn an_option_on_its_last_day_is_worth_what_the_final_level_leaves() {
        // As NSE gave NIFTY's options of 15 December 2026, all 25919.50.
        let last = |strike: &str, side: &str| {
            format!(
                "2026-12-15,2026-12-15,FO,NSE,IDO,1,,NIFTY,,2026-12-15,2026-12-15,{strike},{side},N,1,1,1,17.65,1,1,25900.60,25919.50,1,1,1,1,1,F1,65,,,,,"
            )
        };
        let future = FUTURE.replace("2026-12-29", "2026-12-28");
        let read = |rows: &[&str]| from_nse(&file(rows)).expect("reads").1;
        let options = read(&[
            &last("25900.00", "CE"),
            &last("25900.00", "PE"),
            &last("26000.00", "PE"),
        ]);
        let prices: Vec<_> = options.iter().map(|o| o.price.to_string()).collect();
        assert_eq!(prices, ["19.50", "0", "80.50"]);
        assert!(
            options
                .iter()
                .all(|o| o.final_level == "25919.50".parse().ok())
        );
        let future = &read(&[&future])[0];
        assert_eq!(future.final_level, Some(future.price));
        assert_eq!(read(&[OPTION])[0].final_level, None);
    }

    #[test]
    fn a_file_that_does_not_fit_is_refused_whole() {
        let refused = |text: &str| from_nse(text).expect_err("refused");
        assert_eq!(refused("<html>").fault, DailyFault::BadHeader);
        assert_eq!(refused(&file(&[])).fault, DailyFault::NoRows);
        for bad in [
            OPTION.replacen("2026-12-28", "2026-12-24", 1),
            OPTION.replace("STO", "XYZ"),
            OPTION.replace(",CE,", ",,"),
            OPTION.replace("340.00", ""),
            OPTION.replace("65.21", ""),
            OPTION.replace("65.21", "-1"),
            OPTION.replace("F1,1550", "F1,"),
            OPTION.replace("F1,1550", "F1,0"),
            OPTION.replace(",,,,,", ","),
        ] {
            let error = refused(&file(&[FUTURE, &bad]));
            assert_eq!((error.fault, error.line), (DailyFault::BadRow, 3), "{bad}");
        }
    }
}
