"""EMA crossover with OpenAlgo's prices and indicators, tested in vectorbt."""
import os
from datetime import datetime, timedelta

import numpy as np
import pandas as pd
import vectorbt as vbt
from dotenv import find_dotenv, load_dotenv
from openalgo import api, ta

load_dotenv(find_dotenv(), override=False)

SYMBOL = "SBIN"
INTERVAL = "15m"
FAST_EMA = 10
SLOW_EMA = 20
FEES = 0.00111

client = api(
    api_key=os.getenv("OPENALGO_API_KEY"),
    host=os.getenv("OPENALGO_HOST", "http://127.0.0.1:5000"),
)
end_date = datetime.now().date()
start_date = end_date - timedelta(days=365 * 3)
df = client.history(
    symbol=SYMBOL, exchange="NSE", interval=INTERVAL,
    start_date=start_date.strftime("%Y-%m-%d"),
    end_date=end_date.strftime("%Y-%m-%d"),
)
if "timestamp" in df.columns:
    df["timestamp"] = pd.to_datetime(df["timestamp"])
    df = df.set_index("timestamp")
else:
    df.index = pd.to_datetime(df.index)
df = df.sort_index()
if df.index.tz is not None:
    df.index = df.index.tz_convert(None)

close = df["close"]
ema_fast = ta.ema(close, FAST_EMA)
ema_slow = ta.ema(close, SLOW_EMA)
buy_raw = pd.Series(ta.crossover(ema_fast, ema_slow), index=df.index).fillna(False)
sell_raw = pd.Series(ta.crossunder(ema_fast, ema_slow), index=df.index).fillna(False)
entries = ta.exrem(buy_raw, sell_raw)
exits = ta.exrem(sell_raw, buy_raw)

pf = vbt.Portfolio.from_signals(
    close, entries, exits,
    init_cash=1_000_000,
    size=5,
    size_type="amount",
    fees=FEES,
    fixed_fees=20,
    direction="longonly",
    min_size=1,
    size_granularity=1,
    freq="1D",
)
df_bench = client.history(symbol="NIFTY", exchange="NSE_INDEX", interval=INTERVAL)
bench_close = df_bench["close"].reindex(close.index).ffill().bfill()
pf_bench = vbt.Portfolio.from_holding(bench_close, init_cash=1_000_000, fees=FEES, freq="1D")
print(pf.stats())
