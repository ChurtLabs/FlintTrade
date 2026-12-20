//! How the Positions, Orders and Safety widgets look in Practice: the
//! engine's Practice account as [`crate::practice::PracticeDesk`] last read
//! it, and the note the scalper, the option chain and the basket show in
//! Practice, that orders there are simulated in the engine's Practice
//! account. Every word comes from
//! [`flinttrade_view::words::practice`]; the rows from
//! [`flinttrade_view::practice`]. Nothing here places an order.

use flinttrade_core::ist::IstDateTime;
use flinttrade_ui::widgets::numbers_family;
use flinttrade_view::{
    en_in,
    practice::{self as view, Figure},
    system::Tone,
    words::practice as w,
};
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;

use crate::{engine::client::Part, practice::PracticeDesk};

/// The colour of `tone`.
pub fn tone_colour(tone: Tone, cx: &App) -> Hsla {
    let theme = cx.theme();
    match tone {
        Tone::Plain => theme.foreground,
        Tone::Good => theme.success,
        Tone::Warn => theme.warning,
        Tone::Bad => theme.danger,
    }
}

/// A strip across the top of a widget that says `text`.
pub fn banner(text: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .border_b_1()
        .border_color(theme.border)
        .text_color(theme.warning)
        .child(text)
}

/// What was read, or the words for why there is nothing to show.
fn shown<T>(part: Option<&Part<T>>) -> Result<&T, &'static str> {
    match part {
        None => Err(w::NOT_READ),
        Some(Part::Read(value)) => Ok(value),
        Some(Part::NotAllowed) => Err(w::NOT_ALLOWED),
        Some(Part::NotOpen) => Err(w::NOT_OPEN),
    }
}

fn read_at(at: IstDateTime) -> String {
    w::read_at(&format!("{} IST", en_in::time(at.time())))
}

fn title(text: &'static str, at: Option<IstDateTime>, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .flex_none()
        .flex_wrap()
        .gap_x_2()
        .px_2()
        .py_1()
        .items_center()
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_grow(1.)
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .child(text),
        )
        .children(at.map(|at| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(read_at(at))
        }))
}

fn empty(text: &'static str, cx: &App) -> AnyElement {
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .p_4()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text)
        .into_any_element()
}

fn cell(text: impl Into<SharedString>, width: f32) -> Div {
    div().w(px(width)).flex_none().child(text.into())
}

fn header(cells: &[(&'static str, f32)], first: &'static str, cx: &App) -> Div {
    let theme = cx.theme();
    h_flex()
        .px_2()
        .py_1()
        .gap_2()
        .text_xs()
        .text_color(theme.muted_foreground)
        .border_b_1()
        .border_color(theme.border)
        .child(div().flex_1().min_w(px(140.)).child(first))
        .children(cells.iter().map(|(label, width)| cell(*label, *width)))
}

/// The Positions widget in Practice: the open Practice positions.
pub fn positions(practice: &PracticeDesk, cx: &App) -> AnyElement {
    let book = practice.book();
    let body = match shown(book.map(|b| &b.positions)) {
        Err(why) => empty(why, cx),
        Ok(p) if p.positions.is_empty() => empty(w::NO_POSITIONS, cx),
        Ok(p) => {
            let numbers = numbers_family(cx);
            let rows = view::position_rows(p);
            v_flex()
                .flex_1()
                .child(header(
                    &[
                        (w::PRODUCT, 56.),
                        (w::NET, 64.),
                        (w::AVERAGE, 84.),
                        (w::REALISED, 92.),
                        (w::OPEN_PNL, 92.),
                    ],
                    w::SYMBOL,
                    cx,
                ))
                .children(rows.into_iter().map(|row| {
                    let open = tone_colour(row.tone, cx);
                    let symbol = match row.note {
                        Some(note) => format!("{} · {} · {note}", row.symbol, row.exchange),
                        None => format!("{} · {}", row.symbol, row.exchange),
                    };
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .font_family(numbers.clone())
                        .child(div().flex_1().min_w(px(140.)).child(symbol))
                        .child(cell(row.product, 56.))
                        .child(cell(row.net, 64.))
                        .child(cell(row.average, 84.))
                        .child(cell(row.realised, 92.))
                        .child(cell(row.open, 92.).text_color(open))
                }))
                .into_any_element()
        }
    };
    v_flex()
        .size_full()
        .child(title(w::POSITIONS, book.map(|b| b.read_at), cx))
        .child(body)
        .into_any_element()
}

/// The Orders widget in Practice: today's Practice orders.
pub fn orders(practice: &PracticeDesk, cx: &App) -> AnyElement {
    let book = practice.book();
    let body = match shown(book.map(|b| &b.orders)) {
        Err(why) => empty(why, cx),
        Ok(o) if o.orders.is_empty() => empty(w::NO_ORDERS, cx),
        Ok(o) => {
            let numbers = numbers_family(cx);
            let rows = view::order_rows(o);
            v_flex()
                .flex_1()
                .child(header(
                    &[
                        (w::SIDE, 44.),
                        (w::QTY, 56.),
                        (w::TYPE, 56.),
                        (w::PRICE, 84.),
                        (w::FILLED_AT, 84.),
                        (w::STATUS, 96.),
                    ],
                    w::SYMBOL,
                    cx,
                ))
                .children(rows.into_iter().map(|row| {
                    let status = tone_colour(row.tone, cx);
                    h_flex()
                        .px_2()
                        .py_1()
                        .gap_2()
                        .text_sm()
                        .font_family(numbers.clone())
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(140.))
                                .child(format!("{} · {}", row.time, row.symbol)),
                        )
                        .child(cell(row.side, 44.))
                        .child(cell(row.quantity, 56.))
                        .child(cell(row.order_type, 56.))
                        .child(cell(row.price, 84.))
                        .child(cell(row.filled_at.unwrap_or_default(), 84.))
                        .child(cell(row.status, 96.).text_color(status))
                }))
                .into_any_element()
        }
    };
    v_flex()
        .size_full()
        .child(title(w::ORDERS, book.map(|b| b.read_at), cx))
        .child(body)
        .into_any_element()
}

fn figure_line(figure: Figure, cx: &App) -> Div {
    h_flex()
        .flex_wrap()
        .gap_x_2()
        .items_center()
        .text_sm()
        .child(div().flex_grow(1.).child(figure.label))
        .child(
            div()
                .font_family(numbers_family(cx))
                .text_color(tone_colour(figure.tone, cx))
                .child(figure.value),
        )
}

/// The Safety widget's Practice card: the Practice account's figures and
/// the engine's own kill switch.
pub fn safety_card(practice: &PracticeDesk, cx: &App) -> Div {
    let theme = cx.theme();
    let book = practice.book();
    let funds = shown(book.map(|b| &b.funds));
    let positions = shown(book.map(|b| &b.positions));
    let lines: Vec<Div> = match (funds, positions) {
        (Ok(f), Ok(p)) => view::figures(&f.funds, p)
            .into_iter()
            .map(|figure| figure_line(figure, cx))
            .collect(),
        (Err(why), _) | (_, Err(why)) => vec![
            div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(why),
        ],
    };
    v_flex()
        .gap_1()
        .p_2()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .child(title(w::ENTERED_PRACTICE, book.map(|b| b.read_at), cx))
        .children(lines)
        .child(figure_line(
            view::engine_kill_switch(practice.reading()),
            cx,
        ))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(w::SAFETY_DETAIL),
        )
}
