import numpy as np
import pandas as pd
from backtesting import Backtest, Strategy

STAKE = 5


def EMA(values, n):
    """Exponential moving average"""
    return pd.Series(values).ewm(span=n, adjust=False).mean()


def ATR(high, low, close, n=14):
    high, low, close = pd.Series(high), pd.Series(low), pd.Series(close)
    prev = close.shift(1)
    tr = pd.concat([high - low, (high - prev).abs(), (low - prev).abs()], axis=1).max(axis=1)
    return tr.rolling(n).mean()


def BBANDS(data, n, k):
    s = pd.Series(data.Close)
    mean = s.rolling(n).mean()
    std = s.rolling(n).std()
    return mean - k * std, mean + k * std


class Pullback(Strategy):
    fast = 12
    slow = 50
    k = 1.0

    def init(self):
        super().init()
        self.ema_fast = self.I(EMA, self.data.Close, self.fast)
        self.ema_slow = self.I(EMA, self.data.Close, self.slow)
        self.atr = self.I(ATR, self.data.High, self.data.Low, self.data.Close, n=20)
        self.lower, self.upper = self.I(BBANDS, self.data, 20, self.k)

    def next(self):
        super().next()
        close = self.data.Close[-1]
        hour = self.data.index[-1].hour
        if self.position.is_long:
            if close > self.upper[-1] or close < self.ema_slow[-1] - 2 * self.atr[-1]:
                self.position.close()
        elif self.position.is_short:
            if close < self.lower[-1]:
                self.position.close()
        elif 10 <= hour < 14:
            if self.ema_fast[-1] > self.ema_slow[-1] and close < self.lower[-1]:
                self.buy(size=STAKE)
            elif self.ema_fast[-1] < self.ema_slow[-1] and self.data.Close[-2] < close > self.upper[-1]:
                self.sell(size=STAKE)


df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
bt = Backtest(df, Pullback, cash=1000000, commission=.0, exclusive_orders=True)
print(bt.run())
