"""A backtest kept in a function that another part of a program calls."""
try:
    import vectorbt as vbt
except ImportError:
    vbt = None

import talib


def signals(prices, window=14, low=30, high=70):
    rsi = talib.RSI(prices, timeperiod=window)
    return rsi < low, rsi > high


def backtest(df, init_cash=100_000):
    """Buys when the RSI is low and sells when it is high."""
    if df.empty:
        return None
    entries, exits = signals(df["Close"])
    return run(df["Close"], entries, exits, init_cash)


def run(close, entries, exits, cash):
    return vbt.Portfolio.from_signals(close, entries, exits, init_cash=cash, size=10)
