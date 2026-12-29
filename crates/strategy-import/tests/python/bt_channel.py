import backtrader as bt


class Channel(bt.Strategy):
    params = (('entry', 20), ('exit', 10))

    def __init__(self):
        self.up = bt.ind.Highest(self.data.high(-1), period=self.p.entry)
        self.down = bt.ind.Lowest(self.data.low(-1), period=self.p.exit)
        self.trend = bt.ind.EMA(period=50)
        self.count = 0

    def next(self):
        if self.position and self.data.close[0] < self.down[0]:
            self.sell(size=self.position.size)
            self.count += 1
        if not self.position and self.count < 25:
            if self.data.close[0] > self.up[0] and self.trend[0] > self.trend[-1]:
                self.buy(size=4)


cerebro = bt.Cerebro()
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1,
                                        timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.addstrategy(Channel)
cerebro.broker.set_cash(1000000)
cerebro.run()
