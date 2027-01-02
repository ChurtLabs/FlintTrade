"""Buys with all its money, without asking whether it has bought already."""
from backtesting import Backtest, Strategy
from backtesting.test import GOOG, SMA


class AllIn(Strategy):
    days = 20

    def init(self):
        self.average = self.I(SMA, self.data.Close, self.days)

    def next(self):
        if self.data.Close[-1] > self.average[-1]:
            self.buy()
        elif self.data.Close[-1] < self.average[-1]:
            self.position.close()


bt = Backtest(GOOG, AllIn, cash=10_000_000)
bt.run()
