import numpy as np
import pandas as pd


def rsi(series, period=14):
    delta = series.diff()
    gain = delta.clip(lower=0)
    loss = -delta.clip(upper=0)
    avg_gain = gain.ewm(alpha=1 / period, adjust=False).mean()
    avg_loss = loss.ewm(alpha=1 / period, adjust=False).mean()
    rs = avg_gain / avg_loss
    return 100 - 100 / (1 + rs)


def backtest(df, lower=30, upper=70):
    df = df.copy()
    df['rsi'] = rsi(df['Close'], 14)
    df['position'] = np.nan
    df.loc[df['rsi'] < lower, 'position'] = 1
    df.loc[df['rsi'] > upper, 'position'] = -1
    df['position'] = df['position'].ffill().fillna(0)
    df['returns'] = np.log(df['Close'] / df['Close'].shift(1))
    df['strategy'] = df['position'].shift(1) * df['returns']
    return df


if __name__ == '__main__':
    df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
    df = backtest(df)
    print(np.exp(df['strategy'].cumsum()).iloc[-1])
