//! Which platform a pasted strategy came from.

use std::fs;
use std::path::PathBuf;

use flinttrade_strategy_import::{
    Mark, Platform, algotest, amibroker, chartink, flow, pine, python, tradetron,
};

mod common;

/// Every script the tests hold, with the platform it is for.
fn scripts() -> Vec<(Platform, String, String)> {
    let tests = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut found = Vec::new();
    for (folder, endings, platform) in [
        ("pine", &["pine", "v6"][..], Platform::Pine),
        ("python", &["py", "ipynb"][..], Platform::Python),
        ("flow", &["json"][..], Platform::OpenAlgoFlow),
        ("amibroker", &["afl"][..], Platform::AmiBroker),
        ("chartink", &["scan"][..], Platform::Chartink),
        ("tradetron", &["json"][..], Platform::Tradetron),
        ("algotest", &["json"][..], Platform::AlgoTest),
    ] {
        for entry in fs::read_dir(tests.join(folder)).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let ending = path.extension().unwrap_or_default().to_string_lossy();
            // The trades PineWASM made sit beside its scripts, and one scan is
            // a sentence that is not a scan.
            if !endings.contains(&&*ending) || name == "prose.scan" {
                continue;
            }
            found.push((platform, name, fs::read_to_string(&path).unwrap()));
        }
    }
    found
}

#[test]
fn every_script_is_known_from_its_text() {
    let scripts = scripts();
    assert!(scripts.len() > 80, "only {} scripts", scripts.len());
    let wrong: Vec<String> = scripts
        .iter()
        .filter_map(|(platform, name, source)| {
            let guess = Platform::guess(source);
            (guess != Some(*platform)).then(|| format!("{name}: {guess:?}"))
        })
        .collect();
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn windows_line_ends_and_a_byte_order_mark_change_nothing() {
    for (platform, name, source) in scripts() {
        let source = format!("\u{feff}\r\n{}", source.replace('\n', "\r\n"));
        assert_eq!(Platform::guess(&source), Some(platform), "{name}");
    }
}

#[test]
fn a_comment_does_not_decide() {
    let python = "# //@version=5 was the Pine script this came from\n# Buy = Cross(a, b);\nimport pandas as pd\n";
    assert_eq!(Platform::guess(python), Some(Platform::Python));
    let formula = "// import pandas as pd\n/* def on_tick():\nimport os */\nBuy = Cross(C, MA(C, 20));\nSell = 0;\n";
    assert_eq!(Platform::guess(formula), Some(Platform::AmiBroker));
}

#[test]
fn a_notebook_is_python_and_a_pine_library_is_pine() {
    let notebook = r#"{"cells":[{"cell_type":"code","source":["x = 1"]}],"nbformat":4}"#;
    assert_eq!(Platform::guess(notebook), Some(Platform::Python));
    let old = "strategy(\"Old\", overlay=true)\nfast = sma(close, 9)\n";
    assert_eq!(Platform::guess(old), Some(Platform::Pine));
    let library = "//@version=6\nimport someone/ta/7 as more\nstrategy(\"A\")\n";
    assert_eq!(Platform::guess(library), Some(Platform::Pine));
}

#[test]
fn anything_else_is_not_guessed() {
    for text in [
        "",
        "Buy shares when they go up",
        "{\"a\": 1}",
        "[1, 2]",
        // MetaTrader, NinjaTrader and EasyLanguage.
        "#property strict\ndouble Buy;\nvoid OnTick()\n{\n  Buy = 1;\n  OrderSend(_Symbol, OP_BUY, 0.1, Ask, 3, 0, 0);\n}\n",
        "using NinjaTrader.Cbi;\npublic class Sample : Strategy\n{\n  protected override void OnBarUpdate() { EnterLong(); }\n}\n",
        "inputs: Fast(9), Slow(21);\nif Average(Close, Fast) crosses over Average(Close, Slow) then\n  Buy next bar at market;\n",
        // FlintTrade's own code view is opened, not imported.
        "strategy(\"EMA cross\", candle=\"15m\", holding=\"intraday\")\n\ndef on_candle():\n    buy(lots=1)\n",
    ] {
        assert_eq!(Platform::guess(text), None, "{text}");
    }
}

#[test]
fn a_platform_converts_with_its_own_reader() {
    let options = common::options();
    for (platform, name, source) in scripts() {
        let expected = match platform {
            Platform::Pine => pine::convert(&source, &options),
            Platform::Python => python::convert(&source, &options),
            Platform::OpenAlgoFlow => flow::convert(&source, &options),
            Platform::AmiBroker => amibroker::convert(&source, &options),
            Platform::Chartink => chartink::convert(&source),
            Platform::Tradetron => tradetron::convert(&source),
            Platform::AlgoTest => algotest::convert(&source),
        };
        assert!(platform.convert(&source, &options) == expected, "{name}");
    }
}

const ANSWER: &str = r#"Here is the strategy you asked for:

```bash
pip install backtesting
```

```python
from backtesting import Strategy

class Rise(Strategy):
    def init(self):
        pass

    def next(self):
        if not self.position and self.data.Close[-1] > self.data.Close[-2]:
            self.buy(size=1)
```

It buys **when the price rises**. Don't trade it without a test.
"#;

#[test]
fn code_is_found_in_the_answer_of_an_ai_chat() {
    assert_eq!(Platform::guess(ANSWER), Some(Platform::Python));
    let import = Platform::Python.convert(ANSWER, &common::options());
    assert!(import.report.can_start(), "{:?}", import.report);
    let lines = &import.report.lines;
    assert_eq!(lines[0].source, "Here is the strategy you asked for:");
    assert_eq!(lines[0].mark, Mark::LeftOut);
    let buy = lines
        .iter()
        .find(|line| line.source.contains("self.buy"))
        .unwrap();
    assert_eq!((buy.number, buy.mark), (16, Mark::Converted));
    assert_eq!(lines.len(), ANSWER.lines().count());
}
