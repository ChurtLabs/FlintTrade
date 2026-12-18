//! Money across the Python boundary.
//!
//! The engine's money is exact ([`Decimal`]); Python receives it as
//! `decimal.Decimal`, never as a float, so `0.1 + 0.2` stays `0.3`.
//!
//! A money argument may be an `int`, a `decimal.Decimal`, a `str` or a
//! `float`. A float is read through its shortest text, the digits Python's
//! `repr` prints, so `101.35` is exactly 101.35. A `bool` is refused, and so
//! is anything that is not a finite number fitting a decimal (at most 28
//! places).

use flinttrade_backtest::Decimal;
use flinttrade_backtest::money;
use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::sync::PyOnceLock;
use pyo3::types::{PyBool, PyFloat, PyInt, PyString, PyType};

/// An exact money figure: `decimal.Decimal` in Python.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Money(pub Decimal);

static DECIMAL: PyOnceLock<Py<PyType>> = PyOnceLock::new();

/// Python's `decimal.Decimal` class.
fn decimal_class(py: Python<'_>) -> PyResult<&Bound<'_, PyType>> {
    DECIMAL.import(py, "decimal", "Decimal")
}

fn not_a_decimal() -> PyErr {
    PyValueError::new_err("money must be a finite number that fits a decimal (at most 28 places)")
}

/// Decimal text as Python's `str(Decimal)` writes it, which may use an
/// exponent (`1E+2`).
fn parse(text: &str) -> PyResult<Decimal> {
    let text = text.trim();
    Decimal::from_str_exact(text)
        .or_else(|_| Decimal::from_scientific(text))
        .map_err(|_| not_a_decimal())
}

impl<'a, 'py> FromPyObject<'a, 'py> for Money {
    type Error = PyErr;

    fn extract(obj: Borrowed<'a, 'py, PyAny>) -> Result<Self, Self::Error> {
        if obj.is_instance_of::<PyBool>() {
            return Err(PyTypeError::new_err("money must be a number, not a bool"));
        }
        if let Ok(float) = obj.cast::<PyFloat>() {
            return money::from_f64(float.value())
                .map(Money)
                .ok_or_else(not_a_decimal);
        }
        if obj.is_instance_of::<PyInt>()
            || obj.is_instance_of::<PyString>()
            || obj.is_instance(decimal_class(obj.py())?)?
        {
            return parse(&obj.str()?.to_cow()?).map(Money);
        }
        // Anything else that Python can turn into a float (a NumPy float):
        // read through that float's shortest text.
        let value: f64 = obj
            .extract()
            .map_err(|_| PyTypeError::new_err("money must be an int, float, Decimal or str"))?;
        money::from_f64(value).map(Money).ok_or_else(not_a_decimal)
    }
}

impl<'py> IntoPyObject<'py> for Money {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        decimal_class(py)?.call1((self.0.to_string(),))
    }
}

impl<'py> IntoPyObject<'py> for &Money {
    type Target = PyAny;
    type Output = Bound<'py, PyAny>;
    type Error = PyErr;

    fn into_pyobject(self, py: Python<'py>) -> Result<Self::Output, Self::Error> {
        (*self).into_pyobject(py)
    }
}

/// Engine money as Python money.
pub fn many(values: Vec<Decimal>) -> Vec<Money> {
    values.into_iter().map(Money).collect()
}
