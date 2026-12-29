import pandas as pd
import vectorbt as vbt

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
high, low, close = df['High'], df['Low'], df['Close']

breakout = close > high.rolling(40).max().shift(1)
breakdown = close < low.rolling(20).min().shift(1)

# Trade at the open of the next candle.
entries = breakout.vbt.signals.fshift(1)
exits = breakdown.shift(1).fillna(False).astype(bool)

pf = vbt.Portfolio.from_signals(close, entries, exits, price=df['Open'], size=2, init_cash=1_000_000)
print(pf.stats())
