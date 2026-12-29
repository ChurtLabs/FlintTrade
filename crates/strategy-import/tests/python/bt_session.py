import backtrader as bt
import datetime


class OpeningRange(bt.Strategy):
    def __init__(self):
        self.high_of_range = None
        self.low_of_range = None
        self.day = None

    def next(self):
        now = self.data.datetime.time(0)
        today = self.data.datetime.date(0)
        if today != self.day:
            self.day = today
            self.high_of_range = self.data.high[0]
            self.low_of_range = self.data.low[0]
            return
        if now < datetime.time(10, 0):
            self.high_of_range = max(self.high_of_range, self.data.high[0])
            self.low_of_range = min(self.low_of_range, self.data.low[0])
            return
        if now >= datetime.time(15, 0):
            if self.position:
                self.close()
            return
        if not self.position:
            if self.data.close[0] > self.high_of_range:
                self.buy(size=1)
            elif self.data.close[0] < self.low_of_range:
                self.sell(size=1)


cerebro = bt.Cerebro()
cerebro.addstrategy(OpeningRange)
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1, timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.broker.setcash(1000000)
cerebro.run()
