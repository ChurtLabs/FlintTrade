import pandas as pd
import pandas_ta as ta
from backtesting import Backtest, Strategy


def ema(series, length):
    return ta.ema(pd.Series(series), length=length)


class EmaTrail(Strategy):
    fast, slow = 10, 40
    mult = 2.5

    def init(self):
        self.f = self.I(ema, self.data.Close, self.fast)
        self.s = self.I(ema, self.data.Close, self.slow)
        self.atr = self.I(lambda h, l, c: ta.atr(pd.Series(h), pd.Series(l), pd.Series(c), length=14),
                          self.data.High, self.data.Low, self.data.Close)

    def next(self):
        super().next()
        if len(self.trades) > 0:
            for trade in self.trades:
                if trade.is_long:
                    trade.sl = max(trade.sl or -float('inf'), self.data.Close[-1] - self.mult * self.atr[-1])
                else:
                    trade.sl = min(trade.sl or float('inf'), self.data.Close[-1] + self.mult * self.atr[-1])
        elif self.f[-1] > self.s[-1] and self.f[-2] < self.s[-2]:
            self.buy(size=2, sl=self.data.Close[-1] - self.mult * self.atr[-1])
        elif self.f[-1] < self.s[-1] and self.f[-2] > self.s[-2]:
            self.sell(size=2, sl=self.data.Close[-1] + self.mult * self.atr[-1])


df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
bt = Backtest(df, EmaTrail, cash=1000000)
bt.run()
