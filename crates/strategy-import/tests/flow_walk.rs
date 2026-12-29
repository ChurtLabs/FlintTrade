//! Compares converted OpenAlgo Flow workflows with a small walker written
//! from OpenAlgo's own description of a run: the trigger's wires in their
//! order, each question asked once, gates once every answer is there, and an
//! order that changes the position at once.

mod common;

use std::collections::HashMap;

use flinttrade_core::Decimal;
use flinttrade_core::codes::Exchange;
use flinttrade_core::instrument::InstrumentId;
use flinttrade_strategy::Runner;
use flinttrade_strategy::file::Side;
use flinttrade_strategy::orders::{Candle, OrderState};
use flinttrade_strategy::plain::{PlainFiller, PlainRules};
use flinttrade_strategy::runner::replay;
use flinttrade_strategy_import::{Import, Mark, flow};
use serde_json::{Value, json};

/// A small repeatable source of numbers.
struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % limit
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len())]
    }
}

struct Walker<'a> {
    flow: &'a Value,
    price: f64,
    clock: String,
    position: i64,
    answers: HashMap<String, bool>,
}

impl Walker<'_> {
    fn node(&self, id: &str) -> &Value {
        let mut nodes = self.flow["nodes"].as_array().unwrap().iter();
        nodes.find(|node| node["id"] == id).unwrap()
    }

    fn arrive(&mut self, id: &str) {
        let node = self.node(id).clone();
        let data = &node["data"];
        let kind = node["type"].as_str().unwrap();
        let mut answer = None;
        match kind {
            "start" => {}
            "andGate" | "orGate" | "notGate" => {
                if self.answers.contains_key(id) {
                    return;
                }
                let edges = self.flow["edges"].as_array().unwrap();
                let into = edges.iter().filter(|edge| edge["target"] == id);
                let given: Option<Vec<bool>> = into
                    .map(|edge| self.answers.get(edge["source"].as_str().unwrap()).copied())
                    .collect();
                let Some(given) = given else { return };
                answer = Some(match kind {
                    "andGate" => given.iter().all(|yes| *yes),
                    "orGate" => given.iter().any(|yes| *yes),
                    _ => !given[0],
                });
            }
            "priceCondition" | "positionCheck" | "timeWindow" => {
                if self.answers.contains_key(id) {
                    return;
                }
                answer = Some(self.ask(kind, data));
            }
            _ => self.trade(kind, data),
        }
        if let Some(answer) = answer {
            self.answers.insert(id.to_owned(), answer);
        }
        let edges = self.flow["edges"].as_array().unwrap().clone();
        for edge in edges.iter().filter(|edge| edge["source"] == id) {
            let target = edge["target"].as_str().unwrap();
            let is_gate = self.node(target)["type"]
                .as_str()
                .unwrap()
                .ends_with("Gate");
            let goes = match edge["sourceHandle"].as_str() {
                _ if is_gate => true,
                Some("yes") => answer == Some(true),
                Some("no") => answer == Some(false),
                _ => true,
            };
            if goes {
                self.arrive(target);
            }
        }
    }

    fn ask(&self, kind: &str, data: &Value) -> bool {
        match kind {
            "priceCondition" => {
                let limit = data["value"].as_f64().unwrap();
                if data["operator"] == ">" {
                    self.price > limit
                } else {
                    self.price < limit
                }
            }
            "timeWindow" => {
                let clock = self.clock.as_str();
                data["startTime"].as_str().unwrap() <= clock
                    && clock <= data["endTime"].as_str().unwrap()
            }
            _ => {
                let limit = data["threshold"].as_i64().unwrap_or(0);
                match data["condition"].as_str().unwrap() {
                    "exists" => self.position != 0,
                    "not_exists" => self.position == 0,
                    "quantity_above" => self.position > limit,
                    _ => self.position < limit,
                }
            }
        }
    }

    fn trade(&mut self, kind: &str, data: &Value) {
        let sign = if data["action"] == "BUY" { 1 } else { -1 };
        let units = data["quantity"].as_i64().unwrap_or(0);
        self.position = match kind {
            "closePositions" => 0,
            "placeOrder" => self.position + sign * units,
            _ => match data["positionSize"].as_i64().unwrap() {
                0 if self.position == 0 => sign * units,
                target => target,
            },
        };
    }
}

fn workflow(dice: &mut Dice, prices: &[f64]) -> Value {
    let on = |mut data: Value| {
        data["symbol"] = json!("SBIN");
        data["exchange"] = json!("NSE");
        data["product"] = json!("NRML");
        data
    };
    let mut nodes = vec![json!({"id": "n0", "type": "start", "data": {
        "scheduleType": "interval", "intervalValue": 15, "intervalUnit": "minutes"
    }})];
    let mut edges: Vec<Value> = Vec::new();
    let count = 4 + dice.below(8);
    for index in 1..=count {
        let is_question = |node: &Value| {
            let kind = node["type"].as_str().unwrap();
            !matches!(
                kind,
                "start" | "placeOrder" | "smartOrder" | "closePositions"
            )
        };
        let questions: Vec<usize> = (0..index).filter(|own| is_question(&nodes[*own])).collect();
        let shape = dice.below(if questions.len() > 1 { 11 } else { 8 });
        // Most of the workflows people draw send few orders in a run.
        let sent = nodes.iter().filter(|node| {
            matches!(
                node["type"].as_str(),
                Some("placeOrder" | "smartOrder" | "closePositions")
            )
        });
        let shape = if matches!(shape, 5..=7) && sent.count() > dice.below(3) {
            0
        } else {
            shape
        };
        let id = format!("n{index}");
        let (kind, data) = match shape {
            0..=1 => (
                "priceCondition",
                on(json!({
                    "field": "ltp",
                    "operator": dice.pick(&["<", ">"]),
                    "value": dice.pick(prices),
                })),
            ),
            2..=3 => (
                "positionCheck",
                on(json!({
                    "condition": dice.pick(&["exists", "not_exists", "quantity_above", "quantity_below"]),
                    "threshold": dice.pick(&[-5, 0, 5]),
                })),
            ),
            4 => (
                "timeWindow",
                json!({
                    "startTime": dice.pick(&["09:30", "11:00"]),
                    "endTime": dice.pick(&["12:15", "14:30"]),
                }),
            ),
            5..=6 => (
                "placeOrder",
                on(json!({
                    "action": dice.pick(&["BUY", "SELL"]),
                    "quantity": dice.pick(&[5, 5, 10, 3]),
                })),
            ),
            7 if dice.below(4) == 0 => ("closePositions", json!({})),
            7 => (
                "smartOrder",
                on(json!({
                    "action": dice.pick(&["BUY", "SELL"]),
                    "quantity": dice.pick(&[0, 5]),
                    "positionSize": dice.pick(&[-10, -5, 0, 5, 10]),
                })),
            ),
            _ => (
                dice.pick(&["andGate", "orGate", "notGate"]),
                json!({"inputCount": 2}),
            ),
        };
        nodes.push(json!({"id": id, "type": kind, "data": data}));
        if shape >= 8 {
            let first = dice.below(questions.len());
            let second = (first + 1 + dice.below(questions.len() - 1)) % questions.len();
            let inputs = if kind == "notGate" {
                &[first][..]
            } else {
                &[first, second][..]
            };
            for input in inputs {
                edges.push(json!({"source": format!("n{}", questions[*input]), "target": id}));
            }
        } else {
            let from = dice.below(index);
            let mut edge = json!({"source": format!("n{from}"), "target": id});
            if questions.contains(&from) {
                edge["sourceHandle"] = json!(dice.pick(&["yes", "yes", "no"]));
            }
            edges.push(edge);
        }
    }
    json!({"name": "Random", "nodes": nodes, "edges": edges})
}

/// The position after each candle's orders.
fn ours(import: &Import, candles: &[Candle]) -> Vec<Decimal> {
    let file = import.strategy.as_ref().unwrap();
    let mut runner = Runner::new(file, InstrumentId::new(Exchange::Nse, "3045").unwrap()).unwrap();
    let mut filler = PlainFiller::new(PlainRules::of(file, Decimal::ONE, import.start_money));
    let mut position = Decimal::ZERO;
    let mut positions = Vec::new();
    replay(&mut runner, &mut filler, candles, &mut |_, news, _| {
        for update in news {
            if let OrderState::Filled(fill) = &update.state {
                position += if fill.side == Side::Buy {
                    fill.units
                } else {
                    -fill.units
                };
            }
        }
        positions.push(position);
    })
    .unwrap();
    positions.remove(0);
    positions
}

#[test]
fn random_workflows_hold_what_openalgo_would() {
    let candles = &common::candles()[..400];
    let number = |price: Decimal| -> f64 { price.to_string().parse().unwrap() };
    let mut prices: Vec<f64> = candles.iter().map(|candle| number(candle.close)).collect();
    prices.sort_by(f64::total_cmp);
    let prices = [
        prices[60],
        prices[130],
        prices[200],
        prices[270],
        prices[340],
    ];
    let mut dice = Dice(0x2545_F491_4F6C_DD1D);
    let (mut compared, mut traded, mut refused) = (0, 0, 0);
    for round in 0..1500 {
        let flow = workflow(&mut dice, &prices);
        let import = flow::convert(&flow.to_string(), &common::options());
        if import.strategy.is_none() {
            assert_eq!(import.report.notes, ["This workflow places no orders."]);
            continue;
        }
        let is_exact = import.report.lines.iter().all(|line| {
            line.mark != Mark::NotConverted
                && !line
                    .reasons
                    .iter()
                    .any(|reason| reason.starts_with("another order"))
        });
        if !is_exact {
            refused += 1;
            continue;
        }
        let mut position = 0;
        let mut theirs = Vec::new();
        for candle in candles {
            let time = candle.close_time.time();
            let mut walker = Walker {
                flow: &flow,
                price: number(candle.close),
                clock: format!("{:02}:{:02}", time.hour(), time.minute()),
                position,
                answers: HashMap::new(),
            };
            walker.arrive("n0");
            position = walker.position;
            theirs.push(Decimal::from(position));
        }
        theirs.pop();
        let ours = ours(&import, candles);
        if let Some(at) = ours.iter().zip(&theirs).position(|(a, b)| a != b) {
            panic!(
                "round {round}, candle {at}: we hold {}, OpenAlgo {}\n{flow:#}\n{}",
                ours[at],
                theirs[at],
                flinttrade_strategy::code::write(import.strategy.as_ref().unwrap())
            );
        }
        compared += 1;
        traded += usize::from(theirs.iter().any(|units| !units.is_zero()));
    }
    assert!(
        traded > 200,
        "{compared} compared, {traded} of them traded, {refused} not exact"
    );
}
