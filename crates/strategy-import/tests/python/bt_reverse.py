from backtrader import Strategy, Cerebro
import backtrader as bt
import backtrader.indicators as btind


class Reverse(Strategy):
    params = (("fast", 9), ("slow", 21), ("size", 5))

    def __init__(self):
        self.fast = btind.EMA(self.data.close, period=self.params.fast)
        self.slow = btind.ExponentialMovingAverage(self.data.close, period=self.params.slow)
        self.cross = btind.CrossOver(self.fast, self.slow)

    def next(self):
        if self.cross[0] == 1:
            if self.position.size < 0:
                self.close()
            self.buy(size=self.params.size)
        elif self.cross[0] == -1:
            if self.position.size > 0:
                self.close()
            self.sell(size=self.params.size)


cerebro = bt.Cerebro()
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1,
                                        timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.addstrategy(Reverse)
cerebro.broker.set_cash(1000000)
cerebro.run()
