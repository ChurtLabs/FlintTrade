import pandas as pd

df = pd.read_csv('data.csv')
ma = df['Close'].rolling(20).mean()
sd = df['Close'].rolling(20).std()
df['upper'] = ma + 2 * sd
df['lower'] = ma - 2 * sd
df['middle'] = ma

position = None
signals = []

for i in range(20, len(df)):
    price = df.loc[i, 'Close']
    prev = df.iloc[i - 1]
    curr = df.iloc[i]

    if position is None:
        if prev['Close'] < prev['lower'] and price > curr['lower']:
            position = 'LONG'
        elif prev['Close'] > prev['upper'] and price < curr['upper']:
            position = 'SHORT'
    elif position == 'LONG' and price >= curr['middle']:
        position = None
    elif position == 'SHORT' and price <= curr['middle']:
        position = None
    signals.append(position)

df['signal'] = pd.Series(signals)
print(df['signal'].value_counts())
