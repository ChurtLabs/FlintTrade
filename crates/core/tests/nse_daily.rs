//! NSE's daily files on shares: price bands (`sec_list_DDMMYYYY.csv`) and
//! surveillance (`REG1_INDDDMMYY.csv`), in the layouts NSE publishes.

use flinttrade_core::orders::nse_daily::{Band, DailyFault, Measures, PriceBands, Surveillance};
use rust_decimal::Decimal;

const BANDS: &str = "\u{feff}Symbol,Series,Security Name,Band,Remarks\r\n\
BLUECHIP,BE,BLUE CHIP INDIA LIMITED,2,\"GSM STAGE - II\"\r\n\
AGI,EQ,AGI GREENPAC LIMITED,20,\"-\"\r\n\
RELIANCE,EQ,\"RELIANCE INDUSTRIES, LIMITED\",No Band,\"-\"\r\n\
DUAL,EQ,DUAL LIMITED,20,\"-\"\r\n\
DUAL,W1,DUAL LIMITED,5,\"-\"\r\n";

fn d(text: &str) -> Decimal {
    text.parse().expect("decimal")
}

#[test]
fn price_bands_are_read_by_symbol_and_series() {
    let bands = PriceBands::from_nse(BANDS).expect("reads");
    assert_eq!(bands.band("AGI", "EQ"), Some(Band::Percent(20)));
    assert_eq!(bands.band("bluechip", "BE"), Some(Band::Percent(2)));
    assert_eq!(bands.band("RELIANCE", "EQ"), Some(Band::None));
    assert_eq!(bands.band("DUAL", "W1"), Some(Band::Percent(5)));
    assert_eq!(bands.band("AGI", "BE"), None);
    // A share trades in one series; the order names only the symbol.
    assert_eq!(bands.share("BLUECHIP"), Some(Band::Percent(2)));
    assert_eq!(bands.share("DUAL"), Some(Band::Percent(20)));
    assert_eq!(bands.share("NOTLISTED"), None);
}

#[test]
fn a_band_is_a_share_of_the_day_before_close() {
    assert_eq!(
        Band::Percent(20).range(d("250")),
        Some((d("200.00"), d("300.00")))
    );
    assert_eq!(Band::None.range(d("250")), None);
    assert_eq!(Band::Percent(20).range(d("0")), None);
}

#[test]
fn a_band_file_that_does_not_fit_is_refused_whole() {
    let fault = |text: &str| PriceBands::from_nse(text).expect_err("refused").fault;
    let head = "Symbol,Series,Security Name,Band,Remarks\n";
    assert_eq!(fault(""), DailyFault::BadHeader);
    assert_eq!(fault("<html>Access denied</html>"), DailyFault::BadHeader);
    assert_eq!(fault(head), DailyFault::NoRows);
    for row in [
        "AGI,EQ,AGI,wide,\"-\"",
        "AGI,EQ,AGI,0,\"-\"",
        "AGI,EQ,20",
        ",EQ,AGI,20,\"-\"",
    ] {
        let error = PriceBands::from_nse(&format!("{head}{row}\n")).expect_err("refused");
        assert_eq!((error.fault, error.line), (DailyFault::BadRow, 2), "{row}");
    }
    let twice = format!("{head}AGI,EQ,AGI,20,\"-\"\nAGI,EQ,AGI,5,\"-\"\n");
    assert_eq!(fault(&twice), DailyFault::DuplicateSymbol);
}

/// A line of the 63 columns, every code 100 but the ones given by column.
fn line(symbol: &str, series: &str, codes: &[(usize, &str)]) -> String {
    let mut fields = vec!["100".to_owned(); 63];
    for (at, text) in [(1, "NA"), (2, symbol), (3, "N"), (4, "A"), (5, series)] {
        fields[at - 1] = text.to_owned();
    }
    for blank in [13, 14, 24].into_iter().chain(49..=63) {
        fields[blank - 1].clear();
    }
    for (at, text) in codes {
        fields[at - 1] = (*text).to_owned();
    }
    fields.join(",")
}

fn file(lines: &[String]) -> String {
    let mut head = vec!["Filler".to_owned(); 63];
    for (at, text) in [
        "ScripCode",
        "Symbol",
        "Nse Exclusive",
        "Status",
        "Series",
        "GSM",
        "Long_Term_Additional_Surveillance_Measure (Long Term ASM)",
    ]
    .iter()
    .enumerate()
    {
        head[at] = (*text).to_owned();
    }
    format!("{}\n{}\n", head.join(","), lines.join("\n"))
}

#[test]
fn surveillance_stages_are_read_and_100_means_none() {
    let text = file(&[
        line("20MICRONS", "EQ", &[]),
        line("ALPSINDUS", "BE", &[(6, "0"), (19, "1")]),
        line("AARON", "EQ", &[(7, "4"), (10, "2")]),
        line("BROKE", "BZ", &[(9, "2"), (6, "6")]),
    ]);
    let list = Surveillance::from_nse(&text).expect("reads");
    assert_eq!(list.share("20MICRONS"), Some(&Measures::default()));
    let gsm = list.share("alpsindus").expect("listed");
    assert_eq!(
        (gsm.gsm, gsm.esm, gsm.long_term_asm),
        (Some(0), Some(1), None)
    );
    // BE, BZ, ST and SZ shares settle by delivery only: no intraday.
    assert!(gsm.delivery_only);
    let asm = list.share("AARON").expect("listed");
    assert_eq!((asm.long_term_asm, asm.short_term_asm), (Some(4), Some(2)));
    assert!(!asm.delivery_only);
    assert!(asm.under_surveillance());
    let broke = list.share("BROKE").expect("listed");
    assert_eq!((broke.insolvency, broke.gsm), (Some(2), Some(6)));
    assert!(
        !list
            .share("20MICRONS")
            .expect("listed")
            .under_surveillance()
    );
    assert_eq!(list.share("NOTLISTED"), None);
}

#[test]
fn a_surveillance_file_that_does_not_fit_is_refused_whole() {
    let good = line("AARON", "EQ", &[]);
    let error = |text: &str| Surveillance::from_nse(text).expect_err("refused");
    assert_eq!(
        error("Symbol,Series\nAARON,EQ").fault,
        DailyFault::BadHeader
    );
    assert_eq!(error(&file(&[])).fault, DailyFault::NoRows);
    // A new stage the layout does not have is not read as "none".
    let odd = error(&file(&[good.clone(), line("ODD", "EQ", &[(7, "9")])]));
    assert_eq!((odd.fault, odd.line), (DailyFault::BadRow, 3));
    let short = error(&file(&["NA,AARON,N,A,EQ,100".to_owned()]));
    assert_eq!(short.fault, DailyFault::BadRow);
    assert_eq!(
        error(&file(&[good.clone(), good])).fault,
        DailyFault::DuplicateSymbol
    );
}
