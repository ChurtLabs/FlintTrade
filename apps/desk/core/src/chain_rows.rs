//! The option chain's rows as the chain table draws them: plain data.

/// One side of a strike.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Quote {
    /// The last traded price.
    pub ltp: f64,
    /// Implied volatility, a decimal per year (0.13 is 13%).
    pub iv: f64,
    /// Delta against the forward.
    pub delta: f64,
    /// Open interest in units.
    pub oi: u64,
}

/// One strike with its call and put.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Row {
    /// The strike.
    pub strike: f64,
    /// The call.
    pub call: Quote,
    /// The put.
    pub put: Quote,
}
