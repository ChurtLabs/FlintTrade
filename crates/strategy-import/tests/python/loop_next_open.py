import pandas as pd

data = pd.read_csv('data.csv', index_col=0, parse_dates=True)
data['High20'] = data['High'].shift(1).rolling(20).max()
data['Low10'] = data['Low'].shift(1).rolling(10).min()

pos = 0
buy_prices, sell_prices = [], []

n = len(data)
for i in range(20, n - 1):
    if pos == 0 and data['Close'].iat[i] > data['High20'].iat[i]:
        pos = 1
        buy_prices.append(data['Open'].iat[i + 1])
    elif pos == 1 and data['Close'].iat[i] < data['Low10'].iat[i]:
        pos = 0
        sell_prices.append(data['Open'].iat[i + 1])

profit = sum(s - b for b, s in zip(buy_prices, sell_prices))
print(profit)
