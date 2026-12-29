import pandas as pd
from backtesting import Backtest, Strategy
from backtesting.lib import crossover


def SMA(array, n):
    """Simple moving average"""
    return pd.Series(array).rolling(n).mean()


def RSI(array, n):
    """Relative strength index"""
    gain = pd.Series(array).diff()
    loss = gain.copy()
    gain[gain < 0] = 0
    loss[loss > 0] = 0
    rs = gain.ewm(n).mean() / loss.abs().ewm(n).mean()
    return 100 - 100 / (1 + rs)


class System(Strategy):
    d_rsi = 14  # Daily RSI lookback periods
    level = 60

    def init(self):
        self.ma10 = self.I(SMA, self.data.Close, 10)
        self.ma20 = self.I(SMA, self.data.Close, 20)
        self.ma50 = self.I(SMA, self.data.Close, 50)
        self.daily_rsi = self.I(RSI, self.data.Close, self.d_rsi)

    def next(self):
        price = self.data.Close[-1]
        if (not self.position and
                self.daily_rsi[-1] > self.level and
                self.ma10[-1] > self.ma20[-1] > self.ma50[-1]):
            self.buy(sl=.985 * price, size=2)
        elif price < .995 * self.ma10[-1]:
            self.position.close()


df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
backtest = Backtest(df, System, commission=.002, cash=1000000)
stats = backtest.optimize(d_rsi=range(10, 35, 5), level=range(30, 80, 10), maximize='Return [%]')
