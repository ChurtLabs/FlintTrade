import pandas as pd
import vectorbt as vbt

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
macd = vbt.MACD.run(df['Close'], fast_window=12, slow_window=26, signal_window=9, macd_ewm=True, signal_ewm=True)

long_signal = macd.macd_crossed_above(macd.signal)
short_signal = macd.macd_crossed_below(macd.signal)

pf = vbt.Portfolio.from_signals(
    df['Close'], long_signal, short_signal,
    direction='both', size=1, init_cash=500_000, freq='15min')
pf.stats()
