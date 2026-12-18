//! The desk's option chain on GPUI, alone in a window, for the NSH trial.
//!
//! It draws the chain the way the desk's chain panel does: a flex table of
//! every strike, calls left and puts right, the at-the-money strike bold on
//! a tinted row, in-the-money cells shaded, numbers in Geist Mono and words
//! in Barlow (the desk's own embedded fonts), colours from the desk's
//! default theme (Matte), en-IN text from `flinttrade_view::en_in`. Prices
//! arrive as exact decimal strings from the trial's tape and stay
//! [`Decimal`] up to the text.
//!
//! Timing: each frame that draws the chain records when its render began
//! and when its last element painted; once a second a line goes to stderr
//! in the same shape as NSH's `--fps` lines, so one script reads both.
//! Updates that wait for the same frame count as merged (a newer one
//! replaced them before the screen showed them).
//!
//! `nsh-trial-gpui-chain [ws://127.0.0.1:7311/chain]`. It exits after the
//! tape's `done`.

use std::borrow::Cow;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use flinttrade_core::Decimal;
use flinttrade_ui::colour::hsla;
use flinttrade_view::en_in;
use flinttrade_view::theme::{DayResult, ThemeId, palette, type_faces};
use gpui_kit::component::{ActiveTheme as _, Theme, ThemeMode, h_flex, v_flex};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde_json::Value;

const COL_W: f32 = 76.0;
const STRIKE_W: f32 = 84.0;
const REFRESH: Duration = Duration::from_micros(16_667);

const FONTS: [&[u8]; 5] = [
    include_bytes!("../../../../apps/desk/desk/assets/fonts/Barlow-Regular.ttf"),
    include_bytes!("../../../../apps/desk/desk/assets/fonts/Barlow-SemiBold.ttf"),
    include_bytes!("../../../../apps/desk/desk/assets/fonts/Barlow-Bold.ttf"),
    include_bytes!("../../../../apps/desk/desk/assets/fonts/GeistMono-Regular.ttf"),
    include_bytes!("../../../../apps/desk/desk/assets/fonts/GeistMono-Bold.ttf"),
];

/// One side of a strike, as the tape sends it.
#[derive(Clone, Debug, Default)]
struct Side {
    ltp: Decimal,
    iv: f64,
    delta: f64,
    oi: i64,
}

#[derive(Clone, Debug, Default)]
struct Row {
    strike: Decimal,
    call: Side,
    put: Side,
}

#[derive(Clone, Debug, Default)]
struct Snapshot {
    seq: u64,
    phase: String,
    future: Decimal,
    atm: Decimal,
    rows: Vec<Row>,
}

fn dec(v: &Value) -> Decimal {
    v.as_str().and_then(|s| s.parse().ok()).unwrap_or(Decimal::ZERO)
}

fn side(v: &Value) -> Side {
    Side {
        ltp: dec(&v["ltp"]),
        iv: v["iv"].as_f64().unwrap_or(0.0),
        delta: v["d"].as_f64().unwrap_or(0.0),
        oi: v["oi"].as_i64().unwrap_or(0),
    }
}

/// `None` for text that isn't a chain, `Some(None)` for the tape's end.
fn parse(text: &str) -> Option<Option<Snapshot>> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["done"].as_bool() == Some(true) {
        return Some(None);
    }
    let rows = v["rows"]
        .as_array()?
        .iter()
        .map(|r| Row { strike: dec(&r["k"]), call: side(&r["c"]), put: side(&r["p"]) })
        .collect();
    Some(Some(Snapshot {
        seq: v["seq"].as_u64().unwrap_or(0),
        phase: v["phase"].as_str().unwrap_or("").to_owned(),
        future: dec(&v["future"]),
        atm: dec(&v["atm"]),
        rows,
    }))
}

/// Ratios (IV, delta) come as numbers; turned into a decimal for en-IN text
/// only, never used as money.
fn ratio(value: f64, places: u32) -> Decimal {
    Decimal::from_f64_retain(value).unwrap_or(Decimal::ZERO).round_dp(places)
}

fn oi_text(units: i64) -> String {
    if units < 100_000 {
        en_in::quantity(units)
    } else {
        en_in::lakh_crore(Decimal::from(units), 1)
    }
}

/// What one second of frames cost.
#[derive(Default)]
struct Second {
    frames: Vec<Duration>,
    gaps: Vec<Duration>,
    updates: u64,
    merged: u64,
    latency: Vec<Duration>,
}

#[derive(Default)]
struct Timing {
    render_started: Option<Instant>,
    last_paint: Option<Instant>,
    second: Second,
    second_started: Option<Instant>,
    /// When each update the screen has not shown yet arrived.
    pending: Vec<Instant>,
    phase: String,
    process_start: Option<Instant>,
    first_frame_logged: bool,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

fn spread(samples: &mut [Duration]) -> String {
    if samples.is_empty() {
        return "-".into();
    }
    // mean/p50/p95/max, as NSH's `--fps` lines write their spreads.
    samples.sort_unstable();
    let n = samples.len();
    let mean = samples.iter().sum::<Duration>() / n as u32;
    let (p50, p95) = (samples[n / 2], samples[(n * 95 / 100).min(n - 1)]);
    format!("{:.2}/{:.2}/{:.2}/{:.2}", ms(mean), ms(p50), ms(p95), ms(samples[n - 1]))
}

fn rss_mb() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmRSS:"))
                .and_then(|l| l.split_whitespace().nth(1).and_then(|kb| kb.parse::<f64>().ok()))
        })
        .map_or("-".into(), |kb| format!("{:.1}MB", kb / 1024.0))
}

impl Timing {
    fn painted(&mut self, now: Instant) {
        if let Some(start) = self.render_started.take() {
            self.second.frames.push(now - start);
        }
        if let Some(last) = self.last_paint {
            self.second.gaps.push(now - last);
        }
        self.last_paint = Some(now);
        let shown = self.pending.len() as u64;
        if shown > 0 {
            self.second.merged += shown - 1;
            for at in self.pending.drain(..) {
                self.second.latency.push(now - at);
            }
        }
        if !self.first_frame_logged {
            self.first_frame_logged = true;
            if let Some(start) = self.process_start {
                eprintln!("startup first_frame {:.0}", ms(now - start));
            }
        }
        self.flush(now);
    }

    fn flush(&mut self, now: Instant) {
        let started = *self.second_started.get_or_insert(now);
        if now - started < Duration::from_secs(1) {
            return;
        }
        let mut s = std::mem::take(&mut self.second);
        let over = s.gaps.iter().filter(|g| **g > REFRESH.mul_f32(1.5)).count();
        eprintln!(
            "gpui::fps phase={} frames={} frame={} gap={} over={:.0}% updates={} merged={} latency={} rss={}",
            self.phase,
            s.frames.len(),
            spread(&mut s.frames),
            spread(&mut s.gaps),
            100.0 * over as f64 / s.gaps.len().max(1) as f64,
            s.updates,
            s.merged,
            spread(&mut s.latency),
            rss_mb(),
        );
        self.second_started = Some(now);
    }
}

struct Chain {
    snapshot: Snapshot,
    timing: Rc<RefCell<Timing>>,
}

impl Chain {
    fn side_cells(&self, row: &Row, call: bool, cx: &App) -> Vec<AnyElement> {
        let theme = cx.theme();
        let s = if call { &row.call } else { &row.put };
        let itm = if call { row.strike < self.snapshot.future } else { row.strike > self.snapshot.future };
        let mut texts = vec![
            oi_text(s.oi),
            en_in::percent(ratio(s.iv * 100.0, 1), 1),
            en_in::number(ratio(s.delta, 2), 2),
            en_in::number(s.ltp, 2),
        ];
        if !call {
            texts.reverse();
        }
        texts
            .into_iter()
            .enumerate()
            .map(|(i, text)| {
                let ltp = if call { i == 3 } else { i == 0 };
                div()
                    .w(px(COL_W))
                    .flex_none()
                    .px_1()
                    .text_right()
                    .font_family(theme.mono_font_family.clone())
                    .when(itm, |d| d.bg(theme.muted.opacity(0.5)))
                    .when(ltp, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .child(text)
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for Chain {
    fn render(&mut self, _: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.timing.borrow_mut().render_started = Some(Instant::now());
        let theme = cx.theme().clone();
        let head = |t: &str| div().w(px(COL_W)).flex_none().px_1().text_right().child(t.to_owned());
        let names = ["OI", "IV", "Delta", "LTP"];
        let header = h_flex()
            .py_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .children(names.iter().map(|n| head(n)))
            .child(div().w(px(STRIKE_W)).flex_none().text_center().child("Strike"))
            .children(names.iter().rev().map(|n| head(n)));
        let mut table = v_flex()
            .child(
                h_flex()
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().w(px(COL_W * 4.0)).text_center().text_color(theme.green).child("Calls (CE)"))
                    .child(div().w(px(STRIKE_W)).flex_none())
                    .child(div().w(px(COL_W * 4.0)).text_center().text_color(theme.red).child("Puts (PE)")),
            )
            .child(header);
        for row in &self.snapshot.rows {
            let atm = row.strike == self.snapshot.atm;
            table = table.child(
                h_flex()
                    .py_0p5()
                    .text_sm()
                    .border_b_1()
                    .border_color(theme.border)
                    .when(atm, |d| d.bg(theme.primary.opacity(0.12)))
                    .children(self.side_cells(row, true, cx))
                    .child(
                        div()
                            .w(px(STRIKE_W))
                            .flex_none()
                            .text_center()
                            .font_family(theme.mono_font_family.clone())
                            .when(atm, |d| d.font_weight(FontWeight::BOLD).text_color(theme.primary))
                            .child(en_in::number(row.strike, 0)),
                    )
                    .children(self.side_cells(row, false, cx)),
            );
        }
        let timing = self.timing.clone();
        div()
            .size_full()
            .relative()
            .bg(theme.background)
            .text_color(theme.foreground)
            .font_family(theme.font_family.clone())
            .p_2()
            .child(
                h_flex()
                    .gap_4()
                    .pb_2()
                    .child(format!("NIFTY FUT {}", en_in::number(self.snapshot.future, 2)))
                    .child(format!("#{} {}", self.snapshot.seq, self.snapshot.phase)),
            )
            .child(table)
            // Painted last: the frame's end.
            .child(
                canvas(|_, _, _| {}, move |_, _, _, _| timing.borrow_mut().painted(Instant::now()))
                    .absolute()
                    .size_0(),
            )
    }
}

/// The desk's default look: Matte, its fonts, its colours for the slots
/// this screen uses.
fn look(cx: &mut App) {
    if let Err(e) = cx.text_system().add_fonts(FONTS.iter().map(|b| Cow::Borrowed(*b)).collect()) {
        eprintln!("fonts: {e}");
    }
    let p = palette(ThemeId::Matte, DayResult::None);
    let mode = if ThemeId::Matte.is_dark() { ThemeMode::Dark } else { ThemeMode::Light };
    Theme::change(mode, None, cx);
    Theme::update(cx, |t| {
        t.colors.background = hsla(p.base);
        t.colors.foreground = hsla(p.ink);
        t.colors.muted = hsla(p.base_3);
        t.colors.muted_foreground = hsla(p.ink_2);
        t.colors.border = hsla(p.line_soft);
        t.colors.primary = hsla(p.accent);
        t.colors.green = hsla(p.up);
        t.colors.red = hsla(p.down);
        t.font_family = type_faces::BARLOW.into();
        t.mono_font_family = type_faces::GEIST_MONO.into();
    });
}

fn main() {
    let process_start = Instant::now();
    let url = std::env::args().nth(1).unwrap_or_else(|| "ws://127.0.0.1:7311/chain".into());
    let (tx, rx) = async_channel::unbounded::<(Instant, Option<Snapshot>)>();
    std::thread::spawn(move || {
        let (mut socket, _) = match tungstenite::connect(url.as_str()) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("cannot connect to {url}: {e}");
                let _ = tx.send_blocking((Instant::now(), None));
                return;
            }
        };
        while let Ok(msg) = socket.read() {
            if let tungstenite::Message::Text(text) = msg {
                match parse(&text) {
                    Some(Some(snap)) => {
                        if tx.send_blocking((Instant::now(), Some(snap))).is_err() {
                            return;
                        }
                    }
                    Some(None) => break,
                    None => {}
                }
            }
        }
        let _ = tx.send_blocking((Instant::now(), None));
    });

    gpui_kit::application().with_assets(gpui_kit::assets::Assets).run(move |cx| {
        gpui_kit::init(cx);
        look(cx);
        let timing = Rc::new(RefCell::new(Timing { process_start: Some(process_start), ..Default::default() }));
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::centered(None, size(px(780.), px(1040.)), cx)),
            titlebar: Some(TitlebarOptions { title: Some("Option chain (GPUI)".into()), ..Default::default() }),
            ..Default::default()
        };
        let opened = gpui_kit::open_window(options, cx, {
            let timing = timing.clone();
            move |_, cx| cx.new(|_| Chain { snapshot: Snapshot::default(), timing })
        });
        cx.spawn(async move |cx| {
            let Ok((_, view)) = opened.await else {
                eprintln!("cannot open the window");
                let _ = cx.update(|cx| cx.quit());
                return;
            };
            while let Ok((at, snap)) = rx.recv().await {
                let Some(snap) = snap else { break };
                {
                    let mut t = timing.borrow_mut();
                    t.pending.push(at);
                    t.second.updates += 1;
                    if t.phase != snap.phase {
                        eprintln!("phase {}", snap.phase);
                        t.phase.clone_from(&snap.phase);
                    }
                }
                let _ = view.update(cx, |chain, cx| {
                    chain.snapshot = snap;
                    cx.notify();
                });
            }
            eprintln!("done");
            let _ = cx.update(|cx| cx.quit());
        })
        .detach();
    });
}
