"""A backtest kept in a class, with its prices handed over."""
import pandas as pd
import vectorbt as vbt


class TrendFollower:
    def __init__(self, fast: int = 10, slow: int = 30):
        self.fast = fast
        self.slow = slow

    def run_backtest(self, df: pd.DataFrame, cash: float = 50_000) -> dict:
        df = df.copy()
        fast = vbt.MA.run(df["close"], window=self.fast).ma
        slow = vbt.MA.run(df["close"], window=self.slow).ma
        entries = (fast > slow) & (fast.shift(1) <= slow.shift(1))
        exits = (fast < slow) & (fast.shift(1) >= slow.shift(1))
        portfolio = vbt.Portfolio.from_signals(
            df["close"], entries=entries, exits=exits, init_cash=cash, size=5
        )
        return {"return": portfolio.total_return()}
