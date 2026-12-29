import pandas as pd
from backtesting import Backtest
from backtesting.lib import SignalStrategy, TrailingStrategy
from backtesting.test import SMA


class SmaCross(SignalStrategy, TrailingStrategy):
    n1 = 10
    n2 = 25

    def init(self):
        super().init()
        sma1 = self.I(SMA, self.data.Close, self.n1)
        sma2 = self.I(SMA, self.data.Close, self.n2)
        signal = (pd.Series(sma1) > sma2).astype(int).diff().fillna(0)
        signal = signal.replace(-1, 0)
        entry_size = signal * 5
        self.set_signal(entry_size=entry_size)
        self.set_trailing_sl(2)


df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
bt = Backtest(df, SmaCross, cash=1000000)
bt.run()
