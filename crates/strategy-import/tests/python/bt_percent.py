import backtrader as bt


class Momentum(bt.Strategy):
    params = (('period', 40),)

    def __init__(self):
        self.mom = bt.indicators.ROC(self.data.close, period=self.p.period)
        self.bar = 0

    def next(self):
        self.bar += 1
        if self.bar % 5 != 0:
            return
        if self.mom[0] > 0.005:
            self.order_target_percent(target=0.95)
        elif self.mom[0] < -0.005:
            self.order_target_percent(target=0.0)


cerebro = bt.Cerebro()
cerebro.addstrategy(Momentum)
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1, timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.broker.setcash(1000000)
cerebro.addsizer(bt.sizers.PercentSizer, percents=90)
cerebro.run()
