import numpy as np
import pandas as pd


def backtest(df, lookback=20, max_hold=40):
    """Channel breakout, always out after max_hold candles."""
    close = df['Close'].values
    high = df['High'].values
    low = df['Low'].values
    position = 0
    entry_index = 0
    pnl = 0.0
    entry = 0.0
    for i in range(lookback, len(close)):
        upper = np.max(high[i - lookback:i])
        lower = low[i-lookback:i].min()
        if position != 0 and i - entry_index >= max_hold:
            pnl += (close[i] - entry) * position
            position = 0
            continue
        if close[i] > upper and position <= 0:
            if position == -1:
                pnl += entry - close[i]
            position = 1
            entry = close[i]
            entry_index = i
        elif close[i] < lower and position >= 0:
            if position == 1:
                pnl += close[i] - entry
            position = -1
            entry = close[i]
            entry_index = i
    return pnl


if __name__ == '__main__':
    prices = pd.read_csv('data.csv', parse_dates=['t'])
    print(backtest(prices, lookback=30))
