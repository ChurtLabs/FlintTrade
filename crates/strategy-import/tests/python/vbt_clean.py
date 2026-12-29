import pandas as pd
import vectorbt as vbt

data = pd.read_csv('data.csv', index_col=0, parse_dates=True)
close = data['Close']

fast = vbt.MA.run(close, window=12)
slow = vbt.MA.run(close, window=48)

entries = fast.ma_above(slow)
exits = fast.ma_below(slow)
entries, exits = entries.vbt.signals.clean(exits)

pf = vbt.Portfolio.from_signals(close, entries, exits, size=3, init_cash=1_000_000, freq="15m")
print(pf.sharpe_ratio())
