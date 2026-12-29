import pandas as pd
import numpy as np

STOP_LOSS = 0.01
TARGET = 0.02

data = pd.read_csv('data.csv')
delta = data['Close'].diff()
gain = delta.where(delta > 0, 0).rolling(window=14).mean()
loss = -delta.where(delta < 0, 0).rolling(window=14).mean()
data['RSI'] = 100 - (100 / (1 + gain / loss))
data['SMA'] = data['Close'].rolling(50).mean()

in_position = False
buy_price = None
wins = 0
results = []

for index, row in data.iterrows():
    if pd.isna(row['SMA']):
        continue
    if not in_position:
        if row['RSI'] < 35 and row['Close'] > row['SMA'] * 0.99:
            in_position = True
            buy_price = row['Close']
    else:
        change = (row['Close'] - buy_price) / buy_price
        if change <= -STOP_LOSS or change >= TARGET:
            in_position = False
            results.append(change)
            if change > 0:
                wins += 1
        elif row['RSI'] > 70:
            in_position = False
            results.append(change)

print('Win rate', wins / len(results))
print('Total', np.sum(results))
