import backtrader as bt


class Target(bt.Strategy):
    def __init__(self):
        self.stoch = bt.ind.Stochastic(self.data, period=14, period_dfast=3, period_dslow=3)
        self.long_term = bt.ind.WMA(self.data.close, period=40)

    def next(self):
        k, d = self.stoch.percK[0], self.stoch.percD[0]
        if k > d and k < 50 and self.data.close[0] > self.long_term[0]:
            self.order_target_size(target=6)
        elif k > 80:
            self.order_target_size(target=0)


cerebro = bt.Cerebro()
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1,
                                        timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.addstrategy(Target)
cerebro.broker.set_cash(1000000)

cerebro.run()
