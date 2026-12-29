import pandas as pd
import vectorbt as vbt

price = pd.read_csv('data.csv', index_col=0, parse_dates=True)['Close']
RSI = vbt.IndicatorFactory.from_talib('RSI')
rsi = RSI.run(price, timeperiod=21).real

entries = rsi.vbt.crossed_below(40)
exits = rsi.vbt.crossed_above(65)
entries, exits = pd.Series.vbt.signals.clean(entries, exits)

portfolio = vbt.Portfolio.from_signals(price, entries, exits, sl_stop=0.02, tp_stop=0.02, size=4, init_cash=1e6)
print(portfolio.total_profit())
