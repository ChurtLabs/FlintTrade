import numpy as np
import pandas as pd
import talib as ta
from backtesting import Backtest, Strategy

data = pd.read_csv('data.csv', index_col=0, parse_dates=True)
data['EMA_slow'] = ta.EMA(data.Close, timeperiod=50)
data['EMA_fast'] = ta.EMA(data['Close'], timeperiod=20)
data['RSI'] = ta.RSI(data['Close'], 14)
data['signal'] = np.where((data['EMA_fast'] > data['EMA_slow']) & (data['RSI'] < 45), 1,
                          np.where((data['EMA_fast'] < data['EMA_slow']) & (data['RSI'] > 55), -1, 0))


class Precomputed(Strategy):
    def init(self):
        self.signal = self.I(lambda: self.data.signal)

    def next(self):
        if self.signal[-1] == 1 and not self.position.is_long:
            self.position.close()
            self.buy(size=4)
        elif self.signal[-1] == -1 and self.position.is_long:
            self.position.close()


bt = Backtest(data, Precomputed, cash=1000000)
bt.run()
