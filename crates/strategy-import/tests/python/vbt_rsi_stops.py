import numpy as np
import pandas as pd
import vectorbt as vbt

RSI_WINDOW = 14
OVERSOLD = 30      # buy when it comes back over this
OVERBOUGHT = 70

data = pd.read_csv('data.csv', index_col=0, parse_dates=True)
open_, high, low, close = data['Open'], data['High'], data['Low'], data['Close']

rsi = vbt.RSI.run(close, window=RSI_WINDOW, ewm=True)
entries = rsi.rsi_crossed_above(OVERSOLD)
exits = rsi.rsi_above(OVERBOUGHT)

pf = vbt.Portfolio.from_signals(
    close,
    entries,
    exits,
    open=open_,
    high=high,
    low=low,
    sl_stop=0.01,
    tp_stop=0.03,
    size=5,
    init_cash=1_000_000,
)
print(pf.orders.records_readable)
