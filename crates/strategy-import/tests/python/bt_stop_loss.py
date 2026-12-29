import backtrader as bt


class StopLoss(bt.Strategy):
    params = (('sl', 0.01), ('tp', 0.02), ('fast', 8), ('slow', 34))

    def __init__(self):
        self.ema1 = bt.ind.EMA(self.data, period=self.p.fast)
        self.ema2 = bt.ind.EMA(self.data, period=self.p.slow)
        self.entry_price = 0

    def next(self):
        if not self.position:
            if self.ema1[0] > self.ema2[0] and self.ema1[-1] <= self.ema2[-1]:
                self.buy(size=3)
                self.entry_price = self.data.close[0]
        else:
            if self.data.close[0] <= self.entry_price * (1.0 - self.p.sl):
                self.close()
            elif self.data.close[0] >= self.entry_price * (1.0 + self.p.tp):
                self.close()
            elif self.ema1[0] < self.ema2[0]:
                self.close()


cerebro = bt.Cerebro()
cerebro.addstrategy(StopLoss)
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1, timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.broker.setcash(1000000)
cerebro.run()
