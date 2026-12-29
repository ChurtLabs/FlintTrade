import pandas as pd
import vectorbt as vbt

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
bb = vbt.BBANDS.run(df.Close, window=20, alpha=2)
trend = vbt.MA.run(df.Close, 100, ewm=True).ma

long_entries = bb.close_crossed_above(bb.upper) & (df.Close > trend)
long_exits = bb.close_crossed_below(bb.middle)
short_entries = bb.close_crossed_below(bb.lower) & (df.Close < trend)
short_exits = bb.close_crossed_above(bb.middle)

pf = vbt.Portfolio.from_signals(
    df.Close,
    entries=long_entries,
    exits=long_exits,
    short_entries=short_entries,
    short_exits=short_exits,
    open=df.Open, high=df.High, low=df.Low,
    sl_stop=0.015, sl_trail=True,
    size=3, init_cash=1_000_000,
)
print(pf.trades.records_readable)
