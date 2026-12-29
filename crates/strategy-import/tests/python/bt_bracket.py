import backtrader as bt


class Bracket(bt.Strategy):
    params = (('p1', 5), ('p2', 15), ('limit', 0.005), ('stop', 0.004))

    def __init__(self):
        ma1, ma2 = bt.ind.SMA(period=self.p.p1), bt.ind.SMA(period=self.p.p2)
        self.cross = bt.ind.CrossOver(ma1, ma2)

    def next(self):
        if self.position:
            return
        if self.cross > 0.0:
            close = self.data.close[0]
            self.buy_bracket(size=2, exectype=bt.Order.Market,
                             stopprice=close * (1 - self.p.stop),
                             limitprice=close * (1 + self.p.limit))


cerebro = bt.Cerebro()
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1,
                                        timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.addstrategy(Bracket)
cerebro.broker.set_cash(1000000)

cerebro.run()
