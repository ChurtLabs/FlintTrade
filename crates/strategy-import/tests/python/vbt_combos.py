import numpy as np
import pandas as pd
import vectorbt as vbt

price = pd.read_csv('data.csv', index_col=0, parse_dates=True)['Close']
windows = np.arange(10, 40, 10)
fast_ma, slow_ma = vbt.MA.run_combs(price, window=windows, r=2, short_names=['fast', 'slow'])
entries = fast_ma.ma_crossed_above(slow_ma)
exits = fast_ma.ma_crossed_below(slow_ma)
pf = vbt.Portfolio.from_signals(price, entries, exits, size=1, init_cash=100_000, fees=0.001)
holding = vbt.Portfolio.from_holding(price, size=1, init_cash=100_000)
print(pf.total_return().max(), holding.total_return())
