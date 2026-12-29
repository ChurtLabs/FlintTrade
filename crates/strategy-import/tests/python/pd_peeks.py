import numpy as np
import pandas as pd

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
mid = df['Close'].rolling(30).mean()
std = df['Close'].rolling(30).std()
df['z'] = (df['Close'] - mid) / std
df['returns'] = df['Close'].pct_change().shift(-1)
df['position'] = np.where(df['z'] > 1, -1, np.where(df['z'] < -1, 1, 0))
df['strategy'] = df['position'] * df['returns']
print(df['strategy'].sum())
