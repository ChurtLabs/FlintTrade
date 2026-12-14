//! Dhan's binary market feed, for the Python adapter: the same dicts the
//! adapter built itself, with prices as floats.

use flinttrade_core::Decimal;
use flinttrade_core::brokers::dhan_feed::{self, DepthMessage, Ohlc, Tick, TickDetail};
use flinttrade_core::codes::Exchange;
use pyo3::prelude::*;
use pyo3::types::{PyDict, PyList};

/// A decimal as the float with the same shortest form.
fn float(value: Decimal) -> f64 {
    value.to_string().parse().unwrap_or(f64::NAN)
}

fn exchange(value: Option<Exchange>) -> &'static str {
    value.map_or("", Exchange::code)
}

fn put_ohlc(dict: &Bound<'_, PyDict>, ohlc: &Ohlc) -> PyResult<()> {
    dict.set_item("open", float(ohlc.open))?;
    dict.set_item("close", float(ohlc.close))?;
    dict.set_item("high", float(ohlc.high))?;
    dict.set_item("low", float(ohlc.low))
}

fn tick_dict<'py>(py: Python<'py>, tick: &Tick) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("code", tick.code)?;
    dict.set_item("security_id", tick.security_id.to_string())?;
    dict.set_item("exchange", exchange(tick.exchange))?;
    dict.set_item("ltp", float(tick.ltp))?;
    match &tick.detail {
        TickDetail::Ticker => {}
        TickDetail::Quote { volume, ohlc } => {
            dict.set_item("volume", volume)?;
            put_ohlc(&dict, ohlc)?;
        }
        TickDetail::Full {
            volume,
            open_interest,
            ohlc,
            depth,
        } => {
            dict.set_item("volume", volume)?;
            dict.set_item("oi", open_interest)?;
            put_ohlc(&dict, ohlc)?;
            let levels = PyList::empty(py);
            for level in depth {
                let row = PyDict::new(py);
                row.set_item("bid_quantity", level.bid_quantity)?;
                row.set_item("ask_quantity", level.ask_quantity)?;
                row.set_item("bid_orders", level.bid_orders)?;
                row.set_item("ask_orders", level.ask_orders)?;
                row.set_item("bid_price", float(level.bid_price))?;
                row.set_item("ask_price", float(level.ask_price))?;
                levels.append(row)?;
            }
            dict.set_item("depth", levels)?;
        }
    }
    Ok(dict)
}

fn depth_dict<'py>(py: Python<'py>, message: &DepthMessage) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("code", message.code)?;
    dict.set_item("side", message.side.code())?;
    dict.set_item("security_id", message.security_id.to_string())?;
    dict.set_item("exchange", exchange(message.exchange))?;
    dict.set_item("rows", message.rows)?;
    let rows = PyList::empty(py);
    for row in &message.depth {
        let item = PyDict::new(py);
        item.set_item("price", float(row.price))?;
        item.set_item("quantity", row.quantity)?;
        item.set_item("orders", row.orders)?;
        rows.append(item)?;
    }
    dict.set_item("depth", rows)?;
    Ok(dict)
}

/// One live-feed packet as a tick dict, or `None`.
#[pyfunction]
fn dhan_decode_tick<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Option<Bound<'py, PyDict>>> {
    dhan_feed::decode_tick(data)
        .map(|tick| tick_dict(py, &tick))
        .transpose()
}

/// A 20- or 200-level depth frame as one dict per message.
#[pyfunction]
fn dhan_decode_depth<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Vec<Bound<'py, PyDict>>> {
    dhan_feed::decode_depth(data)
        .iter()
        .map(|message| depth_dict(py, message))
        .collect()
}

pub fn register(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add_function(wrap_pyfunction!(dhan_decode_tick, module)?)?;
    module.add_function(wrap_pyfunction!(dhan_decode_depth, module)?)
}
