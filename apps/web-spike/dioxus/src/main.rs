//! The spike's Demo screen in Dioxus 0.7. Nothing here sends an order.

use dioxus::prelude::*;
use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::words;
use gloo_timers::future::TimeoutFuture;
use web_spike_demo::{self as demo, Market, TicketInput, direction_class, spike_words as w};

const CSS: &str = include_str!("../../shared/spike.css");

fn main() {
    dioxus::launch(App);
}

#[component]
fn App() -> Element {
    let mut market = use_signal(Market::default);
    let mut now = use_signal(demo::now);
    use_future(move || async move {
        loop {
            TimeoutFuture::new(500).await;
            market.write().tick();
            now.set(demo::now());
        }
    });
    let top = demo::top_bar(now());
    let quote = market.read().quote();
    rsx! {
        style { {CSS} }
        header { class: "topbar",
            strong { {words::desk::APP_NAME} }
            span { class: "chip mode", title: "{top.mode_detail}", "{top.mode}" }
            span { class: "chip", "{top.live_lock}" }
            span { class: "chip", "{top.feed}" }
            span { class: "clock", "{top.clock}" }
        }
        div { class: "ticker",
            span { "{quote.symbol}" }
            span { class: "ltp", "{quote.ltp}" }
            span { class: demo::direction_class(quote.direction), "{quote.change} ({quote.change_percent})" }
            span { class: "ticks", "{w::TICKS}: {market.read().ticks()}" }
        }
        main { class: "grid",
            Positions { market, now }
            Ticket { market, now }
            section { class: "panel chart", {w::CHART_PLACEHOLDER} }
        }
    }
}

#[component]
fn Positions(market: Signal<Market>, now: Signal<IstDateTime>) -> Element {
    let view = demo::positions(&market.read(), now());
    rsx! {
        section { class: "panel",
            h2 { {w::POSITIONS} }
            table {
                thead {
                    tr {
                        th { {w::SYMBOL} }
                        th { {words::glossary::QUANTITY} }
                        th { class: "wide", {words::glossary::AVERAGE_PRICE} }
                        th { {words::glossary::LTP} }
                        th { {words::glossary::PNL} }
                    }
                }
                tbody {
                    for row in view.rows {
                        tr { key: "{row.symbol}",
                            td { {row.symbol} }
                            td { "{row.quantity}" }
                            td { class: "wide", "{row.average}" }
                            td { "{row.ltp}" }
                            td { class: direction_class(row.direction), "{row.pnl}" }
                        }
                    }
                }
                tfoot {
                    tr {
                        td { {w::TOTAL} }
                        td {}
                        td { class: "wide" }
                        td {}
                        td { class: direction_class(view.direction), "{view.total}" }
                    }
                }
            }
        }
    }
}

#[component]
fn Ticket(market: Signal<Market>, now: Signal<IstDateTime>) -> Element {
    let mut input = use_signal(TicketInput::default);
    let view = demo::ticket(&input.read(), &market.read(), now());
    let side = input.read().side;
    let side_class = |s: Side| {
        let colour = if s == Side::Buy { "buy" } else { "sell" };
        if s == side {
            format!("active {colour}")
        } else {
            colour.to_owned()
        }
    };
    rsx! {
        section { class: "panel",
            h2 { {w::TICKET} }
            div { class: "form",
                div { class: "sides",
                    for s in [Side::Buy, Side::Sell] {
                        button {
                            class: side_class(s),
                            onclick: move |_| input.write().side = s,
                            {demo::side_word(s)}
                        }
                    }
                }
                label { "CE / PE"
                    select {
                        onchange: move |e| input.write().kind = demo::kind_from(&e.value()),
                        option { value: "CE", "CE" }
                        option { value: "PE", "PE" }
                    }
                }
                label { {words::glossary::STRIKE}
                    input {
                        inputmode: "numeric",
                        value: "{input.read().strike}",
                        oninput: move |e| input.write().strike = e.value(),
                    }
                }
                label { "{words::glossary::QUANTITY} (lot {demo::LOT_SIZE})"
                    input {
                        inputmode: "numeric",
                        value: "{input.read().quantity}",
                        oninput: move |e| input.write().quantity = e.value(),
                    }
                }
                label { {words::glossary::PRICE}
                    input {
                        inputmode: "decimal",
                        value: "{input.read().price}",
                        oninput: move |e| input.write().price = e.value(),
                    }
                }
            }
            if let Some(problem) = view.problem {
                p { class: "problem", "{problem}" }
            } else {
                dl {
                    for (i, (label, value)) in view.lines.into_iter().enumerate() {
                        dt { {label} }
                        dd { class: if i == 0 && !view.lots_ok { "bad" }, "{value}" }
                    }
                }
                h3 { {w::GREEKS} }
                dl {
                    for (label, value) in view.greeks {
                        dt { {label} }
                        dd { "{value}" }
                    }
                }
                h3 { {w::PAYOFF} }
                dl {
                    for (label, value) in view.payoff {
                        dt { {label} }
                        dd { "{value}" }
                    }
                }
                table {
                    tbody {
                        for (at, pnl, direction) in view.payoff_table {
                            tr {
                                td { "{at}" }
                                td { class: direction_class(direction), "{pnl}" }
                            }
                        }
                    }
                }
                if let Some(c) = view.confirmation {
                    div { class: "confirm",
                        p { strong { "{c.headline}" } }
                        p { "{c.quantity} · {c.price} · {c.product}" }
                        p { "{c.mode_notice}" }
                    }
                }
            }
            button { class: "send", disabled: true, {w::SEND} }
            p { class: "note", {w::DEMO_ONLY} }
        }
    }
}
