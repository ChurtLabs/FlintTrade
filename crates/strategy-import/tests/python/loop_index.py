import pandas as pd

df = pd.read_csv('data.csv', index_col=0, parse_dates=True)
df['EMA_fast'] = df['Close'].ewm(span=9, adjust=False).mean()
df['EMA_slow'] = df['Close'].ewm(span=21, adjust=False).mean()

position = 0
entry_price = 0
trades = []

for i in range(1, len(df)):
    # Bullish crossover
    if df['EMA_fast'].iloc[i] > df['EMA_slow'].iloc[i] and df['EMA_fast'].iloc[i-1] <= df['EMA_slow'].iloc[i-1]:
        if position == 0:
            position = 1
            entry_price = df['Close'].iloc[i]
            trades.append({'type': 'BUY', 'price': entry_price, 'time': df.index[i]})
    # Bearish crossover
    elif df['EMA_fast'].iloc[i] < df['EMA_slow'].iloc[i] and df['EMA_fast'].iloc[i-1] >= df['EMA_slow'].iloc[i-1]:
        if position == 1:
            position = 0
            exit_price = df['Close'].iloc[i]
            pnl = exit_price - entry_price
            trades.append({'type': 'SELL', 'price': exit_price, 'time': df.index[i], 'pnl': pnl})

trades_df = pd.DataFrame(trades)
print(f"Total trades: {len(trades_df)}")
print(trades_df['pnl'].sum())
