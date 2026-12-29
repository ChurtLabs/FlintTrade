import pandas as pd

initial_capital = 100000

df = pd.read_csv('data.csv')
df['MA10'] = df['Close'].rolling(10).mean()
df['MA30'] = df['Close'].rolling(30).mean()

cash = initial_capital
shares = 0
highest = 0

for i in range(len(df)):
    price = df['Close'][i]
    if shares == 0 and df['MA10'][i] > df['MA30'][i] and price > df['Open'][i]:
        shares = cash // price
        cash -= shares * price
        highest = price
    elif shares > 0:
        highest = max(highest, price)
        # Trailing stop of 1.5%
        if price < highest * 0.985 or i == len(df) - 1:
            cash += shares * price
            shares = 0

print('Final value:', cash)
