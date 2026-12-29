import numpy as np
import pandas as pd
import matplotlib.pyplot as plt

short_window = 20
long_window = 60

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
df['SMA_short'] = df['Close'].rolling(window=short_window).mean()
df['SMA_long'] = df['Close'].rolling(window=long_window).mean()

df['signal'] = 0
df['signal'] = np.where(df['SMA_short'] > df['SMA_long'], 1, 0)
df['trades'] = df['signal'].diff()

df['returns'] = df['Close'].pct_change()
df['strategy'] = df['signal'].shift(1) * df['returns']
df['equity'] = (1 + df['strategy']).cumprod()
print(df['equity'].iloc[-1])

plt.plot(df['equity'])
plt.show()
