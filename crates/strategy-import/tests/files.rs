//! The files people have from other platforms, as text.

use std::io::{Cursor, Write as _};

use flinttrade_strategy_import::draft::Source;
use flinttrade_strategy_import::files::{FileError, read};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn packed(files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, text) in files {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

/// MetaEditor saves many scripts so.
#[test]
fn a_script_in_utf_16_is_read() {
    let text = "// Größe\r\nvoid OnTick() { }\r\n";
    let units = text.encode_utf16();
    let mut little = vec![0xff, 0xfe];
    little.extend(units.clone().flat_map(u16::to_le_bytes));
    let mut big = vec![0xfe, 0xff];
    big.extend(units.flat_map(u16::to_be_bytes));
    for bytes in [little, big, format!("\u{feff}{text}").into_bytes()] {
        let found = read("Cross.mq5", &bytes).expect("read");
        assert_eq!(found.text, "// Größe\nvoid OnTick() { }\n");
        assert_eq!(found.source, Some(Source::MetaTrader));
    }
}

#[test]
fn an_old_windows_text_is_read() {
    let found = read("old.mq4", b"// Gr\xf6\xdfe\nint start() {}").expect("read");
    assert_eq!(found.text, "// Größe\nint start() {}");
}

#[test]
fn compiled_files_are_refused() {
    for (name, bytes) in [
        ("a.ex5", &b"EX5\0\x01"[..]),
        ("a.EX4", b"x"),
        ("a.eld", b"x"),
        ("a.txt", b"MZ\x90\0\x03"),
    ] {
        assert_eq!(read(name, bytes), Err(FileError::Compiled), "{name}");
    }
    let only_dll = packed(&[("Info.xml", "<a/>"), ("Cross.dll", "MZ")]);
    assert_eq!(read("Cross.zip", &only_dll), Err(FileError::Compiled));
    assert_eq!(read("a.bin", b"\0\x01\x02\0\0"), Err(FileError::Unreadable));
    assert_eq!(
        read("a.zip", b"PK\x03\x04broken"),
        Err(FileError::Unreadable)
    );
}

#[test]
fn a_ninjatrader_export_gives_its_source() {
    let zip = packed(&[
        ("Info.xml", "<NinjaTrader/>"),
        ("Strategies/@Cross.cs", "class Cross : Strategy { }\n"),
        ("Indicators/Mine.cs", "class Mine : Indicator { }\n"),
    ]);
    let found = read("Cross.zip", &zip).expect("read");
    assert_eq!(found.source, Some(Source::NinjaTrader));
    assert_eq!(
        found.text,
        "// Strategies/@Cross.cs\nclass Cross : Strategy { }\n// Indicators/Mine.cs\nclass Mine : Indicator { }\n"
    );
}

const WORKBOOK: &str = r#"<?xml version="1.0"?><workbook xmlns:r="r">
<sheets><sheet name="Prices &amp; signals" sheetId="1" r:id="rId7"/></sheets>
<definedNames><definedName name="Fast">'Prices &amp; signals'!$H$1</definedName></definedNames></workbook>"#;
const RELS: &str =
    r#"<Relationships><Relationship Id="rId7" Target="worksheets/sheet3.xml"/></Relationships>"#;
const STRINGS: &str = r#"<sst><si><t>Date</t></si><si><r><t>Clo</t></r><r><t>se</t></r></si><si><t>Average</t></si><si><t>Signal</t></si></sst>"#;
const SHEET: &str = r#"<worksheet><sheetData>
<row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1" t="s"><v>2</v></c><c r="D1" t="s"><v>3</v></c><c r="H1"><v>9</v></c><c r="I1"><v>777</v></c></row>
<row r="2"><c r="A2"><v>45000</v></c><c r="B2"><v>101.5</v></c></row>
<row r="3"><c r="A3"><v>45001</v></c><c r="B3"><v>102.5</v></c><c r="C3"><f t="shared" ref="C3:C5" si="0">AVERAGE(B2:B3)</f><v>1</v></c><c r="D3"><f>IF(B3&gt;C3*$H$1,"BUY","")</f><v></v></c></row>
<row r="4"><c r="C4"><f t="shared" si="0"/><v>1</v></c><c r="D4"><f>IF(B4&gt;C4*$H$1,"BUY","")</f></c></row>
<row r="5"><c r="C5"><f t="shared" si="0"/><v>1</v></c><c r="D5"><f>IF(B5&gt;C5,"SELL","")</f></c></row>
</sheetData></worksheet>"#;

fn workbook(more: &[(&str, &str)]) -> Vec<u8> {
    let mut files = vec![
        ("xl/workbook.xml", WORKBOOK),
        ("xl/_rels/workbook.xml.rels", RELS),
        ("xl/sharedStrings.xml", STRINGS),
        ("xl/worksheets/sheet3.xml", SHEET),
    ];
    files.extend(more);
    packed(&files)
}

/// The formulas, the headings and the numbers they point at; the prices and
/// other numbers stay behind.
#[test]
fn a_workbook_gives_its_formulas() {
    let found = read("My strategy.xlsx", &workbook(&[])).expect("read");
    assert_eq!(found.source, Some(Source::Excel));
    assert!(found.notes.is_empty());
    assert_eq!(
        found.text,
        "Name Fast is 'Prices & signals'!$H$1
Sheet \"Prices & signals\"
A1 is \"Date\"
B1 is \"Close\"
C1 is \"Average\"
D1 is \"Signal\"
H1 is 9
C3 to C5 = AVERAGE(B2:B3)
D3 to D4 = IF(B3>C3*$H$1,\"BUY\",\"\")
D5 = IF(B5>C5,\"SELL\",\"\")
"
    );
}

/// A workbook as LibreOffice saves it.
#[test]
fn a_real_workbook_is_read() {
    let found = read("averages.xlsx", include_bytes!("draft/averages.xlsx")).expect("read");
    let lines: Vec<&str> = found.text.lines().collect();
    assert!(lines.contains(&"Sheet \"Nifty 5 min\""), "{}", found.text);
    assert!(lines.contains(&"H2 is 9"), "{}", found.text);
    assert!(
        lines.contains(&"C10 to C61 = AVERAGE(B2:B10)"),
        "{}",
        found.text
    );
    assert!(
        lines.contains(&r#"E2 to E61 = IF(AND(C2>D2,$H$2<$I$2),"BUY","SELL")"#),
        "{}",
        found.text
    );
    assert!(!found.text.contains("26003"));
}

#[test]
fn macros_are_named_and_not_read() {
    let macros = workbook(&[("xl/vbaProject.bin", "Sub Buy()")]);
    let found = read("a.xlsm", &macros).expect("read");
    assert!(!found.text.contains("Sub"));
    assert_eq!(
        found.notes,
        ["This workbook has macros. They were not read, and never run."]
    );
}

#[test]
fn a_workbook_with_no_formula_has_no_strategy() {
    let plain = packed(&[
        ("xl/workbook.xml", WORKBOOK),
        ("xl/_rels/workbook.xml.rels", RELS),
        (
            "xl/worksheets/sheet3.xml",
            "<worksheet><sheetData/></worksheet>",
        ),
    ]);
    assert_eq!(read("a.xlsx", &plain), Err(FileError::NoCode));
}

/// A small file may unpack to more than the computer has.
#[test]
fn a_file_that_unpacks_to_too_much_is_refused() {
    let line = "// nothing here at all\n".repeat(1_000_000);
    let zip = packed(&[("a.cs", &line)]);
    assert!(zip.len() < 1_000_000);
    assert_eq!(read("a.zip", &zip), Err(FileError::TooLarge));
}
