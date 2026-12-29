import backtrader as bt


class RsiBands(bt.Strategy):
    params = (('rsi', 14), ('low', 35), ('high', 65), ('bb', 20), ('dev', 2.0), ('stake', 3))

    def __init__(self):
        self.rsi = bt.indicators.RSI(self.data.close, period=self.p.rsi)
        self.bb = bt.indicators.BollingerBands(self.data.close, period=self.p.bb, devfactor=self.p.dev)
        self.oversold = self.rsi < self.p.low

    def next(self):
        price = self.data.close[0]
        long_ok = self.oversold[0] and price < self.bb.lines.mid[0]
        short_ok = self.rsi[0] > self.p.high and price > self.bb.lines.mid[0]
        if self.position.size == 0:
            if long_ok:
                self.buy(size=self.p.stake)
            elif short_ok:
                self.sell(size=self.p.stake)
        elif self.position.size > 0 and price > self.bb.lines.top[0]:
            self.close()
        elif self.position.size < 0 and price < self.bb.lines.bot[0]:
            self.close()


cerebro = bt.Cerebro()
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1,
                                        timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.addstrategy(RsiBands)
cerebro.broker.set_cash(1000000)
cerebro.run()
