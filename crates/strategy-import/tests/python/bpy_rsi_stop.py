from backtesting import Backtest, Strategy
import pandas as pd
import talib


class RsiOscillator(Strategy):
    upper_bound = 65
    lower_bound = 35
    rsi_window = 14

    def init(self):
        self.rsi = self.I(talib.RSI, self.data.Close, self.rsi_window)

    def next(self):
        price = self.data.Close[-1]
        if self.rsi[-1] < self.lower_bound and not self.position:
            self.buy(size=7, sl=price * 0.99, tp=price * 1.015)
        elif self.position and self.rsi[-1] > self.upper_bound:
            self.position.close()


if __name__ == '__main__':
    df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
    Backtest(df, RsiOscillator, cash=1000000).run()
