import backtrader as bt


class StopOrder(bt.Strategy):
    params = (('stop_loss', 0.01), ('trail', False))

    def __init__(self):
        sma = bt.ind.SMA(period=20)
        self.buysig = bt.ind.CrossOver(self.data.close, sma)

    def notify_order(self, order):
        if not order.status == order.Completed:
            return
        if not self.position:
            return
        if not self.p.trail:
            stop_price = order.executed.price * (1.0 - self.p.stop_loss)
            self.sell(exectype=bt.Order.Stop, price=stop_price)
        else:
            self.sell(exectype=bt.Order.StopTrail, trailamount=self.p.trail)

    def next(self):
        if not self.position and self.buysig > 0:
            self.buy()


cerebro = bt.Cerebro()
cerebro.addstrategy(StopOrder)
cerebro.adddata(bt.feeds.GenericCSVData(dataname='data.csv', dtformat=2, openinterest=-1, timeframe=bt.TimeFrame.Minutes, compression=15))
cerebro.broker.setcash(1000000)
cerebro.run()
