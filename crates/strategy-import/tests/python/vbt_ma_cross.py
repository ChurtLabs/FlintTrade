import pandas as pd
import vectorbt as vbt

fast_window = 10
slow_window = 50

price = pd.read_csv('data.csv', index_col=0, parse_dates=True)['Close']

fast_ma = vbt.MA.run(price, fast_window)
slow_ma = vbt.MA.run(price, slow_window)
entries = fast_ma.ma_crossed_above(slow_ma)
exits = fast_ma.ma_crossed_below(slow_ma)

pf = vbt.Portfolio.from_signals(price, entries, exits, size=2, init_cash=1_000_000, fees=0.001, freq='15m')
print(pf.stats())
print(pf.total_return())
pf.plot().show()
