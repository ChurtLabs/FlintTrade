//! The spike's Demo screen in Leptos 0.8. Nothing here sends an order.

use std::time::Duration;

use flinttrade_core::codes::Side;
use flinttrade_core::ist::IstDateTime;
use flinttrade_view::words;
use leptos::prelude::*;
use web_spike_demo::{self as demo, Market, TicketInput, direction_class, spike_words as w};

const CSS: &str = include_str!("../../shared/spike.css");

fn main() {
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let market = RwSignal::new(Market::default());
    let now = RwSignal::new(demo::now());
    set_interval(
        move || {
            market.update(Market::tick);
            now.set(demo::now());
        },
        Duration::from_millis(500),
    );
    let top = Memo::new(move |_| demo::top_bar(now.get()));
    let quote = Memo::new(move |_| market.with(Market::quote));
    view! {
        <style>{CSS}</style>
        <header class="topbar">
            <strong>{words::desk::APP_NAME}</strong>
            <span class="chip mode" title=move || top.with(|t| t.mode_detail.clone())>
                {move || top.with(|t| t.mode.clone())}
            </span>
            <span class="chip">{move || top.with(|t| t.live_lock.clone())}</span>
            <span class="chip">{move || top.with(|t| t.feed.clone())}</span>
            <span class="clock">{move || top.with(|t| t.clock.clone())}</span>
        </header>
        <div class="ticker">
            <span>{demo::FUTURE}</span>
            <span class="ltp">{move || quote.with(|q| q.ltp.clone())}</span>
            <span class=move || {
                quote.with(|q| direction_class(q.direction))
            }>{move || quote.with(|q| format!("{} ({})", q.change, q.change_percent))}</span>
            <span class="ticks">{w::TICKS} ": " {move || market.with(Market::ticks)}</span>
        </div>
        <main class="grid">
            <Positions market now />
            <Ticket market now />
            <section class="panel chart">{w::CHART_PLACEHOLDER}</section>
        </main>
    }
}

#[component]
fn Positions(market: RwSignal<Market>, now: RwSignal<IstDateTime>) -> impl IntoView {
    let view = Memo::new(move |_| demo::positions(&market.read(), now.get()));
    view! {
        <section class="panel">
            <h2>{w::POSITIONS}</h2>
            <table>
                <thead>
                    <tr>
                        <th>{w::SYMBOL}</th>
                        <th>{words::glossary::QUANTITY}</th>
                        <th class="wide">{words::glossary::AVERAGE_PRICE}</th>
                        <th>{words::glossary::LTP}</th>
                        <th>{words::glossary::PNL}</th>
                    </tr>
                </thead>
                <tbody>
                    // Keyed by position, each cell reads its own field: only
                    // the text that moved is patched. Keying by the row's
                    // content instead would rebuild every row that changed.
                    <For
                        each=move || 0..view.with(|v| v.rows.len())
                        key=|i| *i
                        children=move |i| {
                            let cell = move |field: fn(&demo::PositionRow) -> String| {
                                move || view.with(|v| v.rows.get(i).map(field).unwrap_or_default())
                            };
                            view! {
                                <tr>
                                    <td>{cell(|r| r.symbol.to_owned())}</td>
                                    <td>{cell(|r| r.quantity.clone())}</td>
                                    <td class="wide">{cell(|r| r.average.clone())}</td>
                                    <td>{cell(|r| r.ltp.clone())}</td>
                                    <td class=move || {
                                        view.with(|v| v.rows.get(i).map_or("flat", |r| direction_class(r.direction)))
                                    }>{cell(|r| r.pnl.clone())}</td>
                                </tr>
                            }
                        }
                    />
                </tbody>
                <tfoot>
                    <tr>
                        <td>{w::TOTAL}</td>
                        <td></td>
                        <td class="wide"></td>
                        <td></td>
                        <td class=move || {
                            view.with(|v| direction_class(v.direction))
                        }>{move || view.with(|v| v.total.clone())}</td>
                    </tr>
                </tfoot>
            </table>
        </section>
    }
}

#[component]
fn Ticket(market: RwSignal<Market>, now: RwSignal<IstDateTime>) -> impl IntoView {
    let input = RwSignal::new(TicketInput::default());
    let view = Memo::new(move |_| demo::ticket(&input.read(), &market.read(), now.get()));
    let side_class = move |s: Side| {
        let colour = if s == Side::Buy { "buy" } else { "sell" };
        if input.with(|i| i.side) == s {
            format!("active {colour}")
        } else {
            colour.to_owned()
        }
    };
    let side_button = move |s: Side| {
        view! {
            <button class=move || side_class(s) on:click=move |_| input.update(|i| i.side = s)>
                {demo::side_word(s)}
            </button>
        }
    };
    view! {
        <section class="panel">
            <h2>{w::TICKET}</h2>
            <div class="form">
                <div class="sides">{side_button(Side::Buy)} {side_button(Side::Sell)}</div>
                <label>
                    "CE / PE"
                    <select on:change=move |e| {
                        input.update(|i| i.kind = demo::kind_from(&event_target_value(&e)))
                    }>
                        <option value="CE">"CE"</option>
                        <option value="PE">"PE"</option>
                    </select>
                </label>
                <label>
                    {words::glossary::STRIKE}
                    <input
                        inputmode="numeric"
                        prop:value=move || input.with(|i| i.strike.clone())
                        on:input=move |e| input.update(|i| i.strike = event_target_value(&e))
                    />
                </label>
                <label>
                    {words::glossary::QUANTITY} " (lot " {demo::LOT_SIZE} ")"
                    <input
                        inputmode="numeric"
                        prop:value=move || input.with(|i| i.quantity.clone())
                        on:input=move |e| input.update(|i| i.quantity = event_target_value(&e))
                    />
                </label>
                <label>
                    {words::glossary::PRICE}
                    <input
                        inputmode="decimal"
                        prop:value=move || input.with(|i| i.price.clone())
                        on:input=move |e| input.update(|i| i.price = event_target_value(&e))
                    />
                </label>
            </div>
            {move || view.with(|v| match &v.problem {
                Some(problem) => view! { <p class="problem">{problem.clone()}</p> }.into_any(),
                None => preview(v).into_any(),
            })}
            <button class="send" disabled=true>{w::SEND}</button>
            <p class="note">{w::DEMO_ONLY}</p>
        </section>
    }
}

fn lines(lines: &[demo::Line], first_bad: bool) -> impl IntoView + use<> {
    let items = lines
        .iter()
        .enumerate()
        .map(|(i, (label, value))| {
            let bad = (i == 0 && first_bad).then_some("bad");
            view! { <dt>{*label}</dt> <dd class=bad>{value.clone()}</dd> }
        })
        .collect_view();
    view! { <dl>{items}</dl> }
}

fn preview(v: &demo::TicketView) -> impl IntoView + use<> {
    let table = v
        .payoff_table
        .iter()
        .map(|(at, pnl, direction)| {
            view! {
                <tr>
                    <td>{at.clone()}</td>
                    <td class=direction_class(*direction)>{pnl.clone()}</td>
                </tr>
            }
        })
        .collect_view();
    let confirmation = v.confirmation.clone().map(|c| {
        view! {
            <div class="confirm">
                <p><strong>{c.headline}</strong></p>
                <p>{format!("{} · {} · {}", c.quantity, c.price, c.product)}</p>
                <p>{c.mode_notice}</p>
            </div>
        }
    });
    view! {
        {lines(&v.lines, !v.lots_ok)}
        <h3>{w::GREEKS}</h3>
        {lines(&v.greeks, false)}
        <h3>{w::PAYOFF}</h3>
        {lines(&v.payoff, false)}
        <table><tbody>{table}</tbody></table>
        {confirmation}
    }
}
