from backtesting import Backtest, Strategy
from backtesting.lib import crossover, resample_apply
import pandas as pd
import pandas_ta as ta


class MacdTurn(Strategy):
    def init(self):
        self.macd, self.signal = self.I(self.lines, self.data.Close)
        self.trend = self.I(lambda x: pd.Series(x).rolling(100).mean(), self.data.Close)

    @staticmethod
    def lines(close):
        close = pd.Series(close)
        macd = close.ewm(span=12, adjust=False).mean() - close.ewm(span=26, adjust=False).mean()
        return macd, macd.ewm(span=9, adjust=False).mean()

    def next(self):
        if crossover(self.macd, self.signal) and self.data.Close > self.trend:
            self.buy(size=3)
        elif crossover(self.signal, self.macd) and self.data.Close < self.trend:
            self.sell(size=3)


df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
bt = Backtest(df, MacdTurn, cash=1000000, exclusive_orders=True)
bt.run()
