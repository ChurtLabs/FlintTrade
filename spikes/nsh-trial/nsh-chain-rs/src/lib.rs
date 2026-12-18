//! The desk's option chain in NSH, written only in Rust (no TSX, no
//! QuickJS), for the trial. It reads the same tape as the GPUI harness and
//! the TSX screen and draws the same table: every strike, calls left and
//! puts right, the at-the-money strike bold on a tinted row, in-the-money
//! cells shaded, Geist Mono numbers and Barlow words, the desk's Matte
//! colours.
//!
//! Prices stay the tape's decimal strings: they are only regrouped into
//! Indian digits, never turned into floats. IV and delta are ratios and open
//! interest a whole count, so those are plain numbers.
//!
//! Once a second a line goes to the log with the updates, how many were
//! merged before a frame showed them, and the time from arrival to the next
//! display frame (as the TSX screen does). The runtime's own `NSH_FPS=1`
//! lines give frame costs.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use nsh_core::{
    element::{FontAsset, asset, desktop::quit, desktop::window as app_window},
    prelude::*,
};

const GEIST: FontAsset = asset!("fonts/GeistMono-Regular.ttf");
const GEIST_BOLD: FontAsset = asset!("fonts/GeistMono-Bold.ttf");
const BARLOW: FontAsset = asset!("fonts/Barlow-Regular.ttf");
const BARLOW_SEMI: FontAsset = asset!("fonts/Barlow-SemiBold.ttf");

/// The app's UI set (`nsh.json` `"rust"`): its fonts and its root.
#[native_module("trial/native")]
fn native(registry: &mut Registry) {
    registry.assets(assets!());
    registry.register::<App>();
}

const BASE: Rgba = rgb(0x060809);
const INK: Rgba = rgb(0xf2f5f7);
const INK2: Rgba = rgb(0x989ea0);
const LINE: Rgba = rgb(0x383838);
const ACCENT: Rgba = rgb(0x04b488);
const UP: Rgba = rgb(0xa6da74);
const DOWN: Rgba = rgb(0xfe5659);
const ITM: Rgba = rgba(0x25252580);
const ATM: Rgba = rgba(0x04b4881f);
const CLEAR: Rgba = rgba(0x00000000);
const COL_W: f32 = 76.0;
const STRIKE_W: f32 = 84.0;
const NAMES: [&str; 4] = ["OI", "IV", "Delta", "LTP"];

#[derive(Clone, Debug, Default, PartialEq)]
struct Side {
    ltp: String,
    iv: f64,
    d: f64,
    oi: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    k: String,
    c: Side,
    p: Side,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Head {
    future: String,
    atm: String,
    seq: u64,
    phase: String,
}

/// Indian grouping of a whole-number string: 1234567 -> 12,34,567.
fn group(whole: &str) -> String {
    if whole.len() <= 3 {
        return whole.to_owned();
    }
    let (mut rest, last) = whole.split_at(whole.len() - 3);
    let mut parts = Vec::new();
    while rest.len() > 2 {
        let (a, b) = rest.split_at(rest.len() - 2);
        parts.push(b);
        rest = a;
    }
    if !rest.is_empty() {
        parts.push(rest);
    }
    parts.reverse();
    format!("{},{last}", parts.join(","))
}

/// A decimal string, regrouped, never parsed into a float.
fn decimal(text: &str) -> String {
    let (sign, body) = match text.strip_prefix('-') {
        Some(body) => ("-", body),
        None => ("", text),
    };
    match body.split_once('.') {
        Some((whole, fraction)) => format!("{sign}{}.{fraction}", group(whole)),
        None => format!("{sign}{}", group(body)),
    }
}

/// Open interest: grouped below a lakh, else lakh or crore at one place.
fn oi(units: u64) -> String {
    if units < 100_000 {
        group(&units.to_string())
    } else if units < 10_000_000 {
        format!("{} L", decimal(&format!("{:.1}", units as f64 / 100_000.0)))
    } else {
        format!("{} Cr", decimal(&format!("{:.1}", units as f64 / 10_000_000.0)))
    }
}

/// Paise of a tick-exact decimal string, for the in-the-money test.
fn paise(text: &str) -> i64 {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let frac: String = format!("{fraction}00").chars().take(2).collect();
    whole.parse::<i64>().unwrap_or(0) * 100 + frac.parse::<i64>().unwrap_or(0)
}

fn side_of(v: &serde_json::Value) -> Side {
    Side {
        ltp: v["ltp"].as_str().unwrap_or("0").to_owned(),
        iv: v["iv"].as_f64().unwrap_or(0.0),
        d: v["d"].as_f64().unwrap_or(0.0),
        oi: v["oi"].as_u64().unwrap_or(0),
    }
}

/// Per-second tally of updates and arrival-to-frame times.
#[derive(Default)]
struct Tally {
    pending: Vec<Instant>,
    updates: u32,
    merged: u32,
    latency: Vec<f64>,
    since: Option<Instant>,
}

fn spread(xs: &mut [f64]) -> String {
    if xs.is_empty() {
        return "-".into();
    }
    xs.sort_by(|a, b| a.total_cmp(b));
    let n = xs.len();
    let mean = xs.iter().sum::<f64>() / n as f64;
    let at = |i: usize| xs[i.min(n - 1)];
    format!("{mean:.2}/{:.2}/{:.2}/{:.2}", at(n / 2), at(n * 95 / 100), xs[n - 1])
}

/// At the display frame after a batch of updates: their arrival-to-frame
/// times, and the per-second log line.
fn on_frame(tally: &RefCell<Tally>, phase: &str) {
    let now = Instant::now();
    let mut t = tally.borrow_mut();
    let pending = std::mem::take(&mut t.pending);
    if !pending.is_empty() {
        t.merged += pending.len() as u32 - 1;
        for at in pending {
            t.latency.push(now.duration_since(at).as_secs_f64() * 1000.0);
        }
    }
    let since = *t.since.get_or_insert(now);
    if now.duration_since(since) >= Duration::from_secs(1) {
        let mut lat = std::mem::take(&mut t.latency);
        log::info!(
            target: "nsh-trial::lat",
            "phase={phase} updates={} merged={} latency={}",
            t.updates,
            t.merged,
            spread(&mut lat)
        );
        t.updates = 0;
        t.merged = 0;
        t.since = Some(now);
    }
}

/// One price cell: right-aligned Geist Mono, shaded when in the money.
fn cell(content: impl Fn() -> String + 'static, itm: impl Fn() -> bool + 'static, bold: bool) -> AnyElement {
    view()
        .w(px(COL_W))
        .px(px(4.0))
        .bg(move || if itm() { ITM } else { CLEAR })
        .child(
            text(move || SharedString::from(content()))
                .font_family(if bold { GEIST_BOLD.family } else { GEIST.family })
                .text_size(px(14.0))
                .text_color(INK)
                .tabular_nums()
                .text_right(),
        )
        .into_element()
}

fn header(name: &'static str, width: f32) -> AnyElement {
    view()
        .w(px(width))
        .px(px(4.0))
        .child(
            text(name)
                .font_family(BARLOW.family)
                .text_size(px(12.0))
                .text_color(INK2)
                .text_center(),
        )
        .into_element()
}

/// The four cells of one side of a strike, calls outward-in, puts inward-out.
fn side_cells(row: ReadSignal<Row>, head: Signal<Head>, call: bool) -> Vec<AnyElement> {
    let pick = move || if call { row.get().c } else { row.get().p };
    let itm = move || {
        let k = paise(&row.get().k);
        let f = paise(&head.get().future);
        if call { k < f } else { k > f }
    };
    let mut cells = vec![
        cell(move || oi(pick().oi), itm, false),
        cell(move || format!("{:.1}%", pick().iv * 100.0), itm, false),
        cell(move || format!("{:.2}", pick().d), itm, false),
        cell(move || decimal(&pick().ltp), itm, true),
    ];
    if !call {
        cells.reverse();
    }
    cells
}

fn strike_row(row: ReadSignal<Row>, head: Signal<Head>) -> AnyElement {
    let atm = move || row.get().k == head.get().atm;
    view()
        .flex_row()
        .border_b(px(1.0))
        .border_color(LINE)
        .bg(move || if atm() { ATM } else { CLEAR })
        .children(side_cells(row, head, true))
        .child(
            view().w(px(STRIKE_W)).child(
                text(move || SharedString::from(decimal(&row.get().k)))
                    .font_family(move || if atm() { GEIST_BOLD.family } else { GEIST.family })
                    .text_size(px(14.0))
                    .text_color(move || if atm() { ACCENT } else { INK })
                    .tabular_nums()
                    .text_center(),
            ),
        )
        .children(side_cells(row, head, false))
        .into_element()
}

/// Reads the tape on the runtime's blocking threads, one message at a time,
/// and applies each on the engine thread.
async fn follow(head: Signal<Head>, rows: Signal<Vec<Row>>, tally: Rc<RefCell<Tally>>) {
    let connected = blocking(|| tungstenite::connect("ws://127.0.0.1:7311/chain").map(|(s, _)| s)).await;
    let socket = match connected {
        Ok(Ok(socket)) => Arc::new(Mutex::new(socket)),
        _ => {
            log::error!(target: "nsh-trial", "cannot connect to the tape");
            return;
        }
    };
    loop {
        let s = socket.clone();
        let Ok(Ok(message)) = blocking(move || s.lock().unwrap().read()).await else {
            log::error!(target: "nsh-trial", "tape closed");
            return;
        };
        let tungstenite::Message::Text(body) = message else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(body.as_str()) else { continue };
        if v.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
            log::info!(target: "nsh-trial", "done");
            timer(Duration::from_millis(50)).await;
            quit();
            return;
        }
        let phase = v["phase"].as_str().unwrap_or("").to_owned();
        if phase != head.get_untracked().phase {
            log::info!(target: "nsh-trial", "phase {phase}");
        }
        {
            let mut t = tally.borrow_mut();
            if t.pending.is_empty() {
                let tally = tally.clone();
                request_animation_frame(move |_| {
                    on_frame(&tally, &head.get_untracked().phase);
                });
            }
            t.pending.push(Instant::now());
            t.updates += 1;
        }
        let next: Vec<Row> = v["rows"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|r| Row {
                        k: r["k"].as_str().unwrap_or("0").to_owned(),
                        c: side_of(&r["c"]),
                        p: side_of(&r["p"]),
                    })
                    .collect()
            })
            .unwrap_or_default();
        batch(|| {
            head.set(Head {
                future: v["future"].as_str().unwrap_or("0").to_owned(),
                atm: v["atm"].as_str().unwrap_or("0").to_owned(),
                seq: v["seq"].as_u64().unwrap_or(0),
                phase,
            });
            rows.set(next);
        });
    }
}

/// The screen.
#[component]
pub fn App() -> impl IntoElement {
    let head = signal(Head::default());
    let rows = signal(Vec::<Row>::new());
    let tally = Rc::new(RefCell::new(Tally::default()));
    spawn(follow(head, rows, tally));

    let content = move || {
        let banner = |name: &'static str, color: Rgba| {
            view().w(px(COL_W * 4.0)).child(
                text(name)
                    .font_family(BARLOW_SEMI.family)
                    .text_size(px(12.0))
                    .text_color(color)
                    .text_center(),
            )
        };
        view()
            .flex_1()
            .bg(BASE)
            .p(px(8.0))
            .child(
                view()
                    .flex_row()
                    .gap_4()
                    .pb(px(8.0))
                    .child(
                        text(move || SharedString::from(format!("NIFTY FUT {}", decimal(&head.get().future))))
                            .font_family(BARLOW.family)
                            .text_size(px(16.0))
                            .text_color(INK),
                    )
                    .child(
                        text(move || {
                            let h = head.get();
                            SharedString::from(format!("#{} {}", h.seq, h.phase))
                        })
                        .font_family(BARLOW.family)
                        .text_size(px(16.0))
                        .text_color(INK2),
                    ),
            )
            .child(
                view()
                    .flex_row()
                    .child(banner("Calls (CE)", UP))
                    .child(view().w(px(STRIKE_W)))
                    .child(banner("Puts (PE)", DOWN)),
            )
            .child(
                view()
                    .flex_row()
                    .py(px(4.0))
                    .border_b(px(1.0))
                    .border_color(LINE)
                    .children(NAMES.iter().map(|n| header(n, COL_W)).collect::<Vec<_>>())
                    .child(header("Strike", STRIKE_W))
                    .children(NAMES.iter().rev().map(|n| header(n, COL_W)).collect::<Vec<_>>()),
            )
            .child(each(rows, |row: &Row| row.k.clone(), move |row, _| strike_row(row, head)))
    };
    app_window().id("main").content(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_indian_digits() {
        assert_eq!(decimal("24150.05"), "24,150.05");
        assert_eq!(decimal("1234567.5"), "12,34,567.5");
        assert_eq!(oi(1_250_000), "12.5 L");
        assert_eq!(oi(25_000_000), "2.5 Cr");
        assert_eq!(paise("24150.5"), 2_415_050);
    }
}
