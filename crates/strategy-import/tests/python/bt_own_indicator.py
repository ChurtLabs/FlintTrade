import backtrader as bt


class Keltner(bt.Indicator):
    lines = ('mid', 'upper', 'lower',)
    params = (('period', 20), ('mult', 1.5),)
    plotinfo = dict(subplot=False)

    def __init__(self):
        self.lines.mid = bt.indicators.EMA(self.data.close, period=self.params.period)
        atr = bt.indicators.ATR(self.data, period=self.params.period)
        self.l.upper = self.l.mid + atr * self.p.mult
        self.l.lower = self.l.mid - atr * self.p.mult


class Breakout(bt.Strategy):
    params = dict(stake=2, trail=0.012)

    def __init__(self):
        self.k = Keltner(self.data, period=15)
        self.order = None

    def notify_order(self, order):
        if order.status in [order.Completed, order.Canceled, order.Margin]:
            self.order = None

    def next(self):
        if self.order:
            return
        if not self.position:
            if self.data.close[0] > self.k.upper[0] and self.data.close[-1] <= self.k.upper[-1]:
                self.order = self.buy(size=self.p.stake)
        elif self.data.close[0] < self.k.mid[0]:
            self.order = self.close()


cerebro = bt.Cerebro()
cerebro.addstrategy(Breakout)
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1, timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.broker.setcash(1000000)
cerebro.run()
