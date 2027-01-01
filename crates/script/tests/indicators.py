# Every indicator of OpenAlgo's package on made-up prices. What it prints
# with the package's compiled core is kept in `indicators.txt`.
import inspect
import math

import numpy as np
import pandas as pd
from openalgo import ta

N = 320
when = pd.date_range("2026-12-01 09:15", periods=N, freq="5min", tz="Asia/Kolkata")
close = pd.Series([500 + 20 * math.sin(i / 9) + 7 * math.sin(i * 1.7) + i / 20 for i in range(N)], index=when)
open_ = close.shift(1).fillna(499.0)
high = np.maximum(open_, close) + [1 + abs(3 * math.sin(i * 2.3)) for i in range(N)]
low = np.minimum(open_, close) - [1 + abs(3 * math.cos(i * 1.9)) for i in range(N)]
volume = pd.Series([1000.0 + (i * 7919) % 613 for i in range(N)], index=when)
average = close.rolling(5).mean()
GIVEN = {
    "data": close, "close": close, "open_prices": open_, "high": high, "low": low, "volume": volume,
    "data1": close, "asset": close, "series1": close, "data2": volume, "market": volume, "series2": average.bfill(),
    "primary": close > average, "secondary": close < average, "expr": close > average, "array": close,
}
SPANS = {"period": 7, "length": 5}


def shown(value):
    values = np.asarray(value, dtype=float)
    ok = values[np.isfinite(values)]
    last = values[-1] if len(values) else math.nan
    return f"{len(values)} {len(ok)} {last:.5f} {ok.sum():.3f}"


for name in sorted(dir(ta)):
    call = getattr(ta, name)
    if name.startswith("_") or not inspect.ismethod(call):
        continue
    given = {}
    for part, about in inspect.signature(call).parameters.items():
        if part in GIVEN:
            given[part] = GIVEN[part]
        elif about.default is inspect.Parameter.empty and about.kind is about.POSITIONAL_OR_KEYWORD:
            given[part] = SPANS.get(part, 1)
    try:
        found = call(**given)
    except Exception as error:
        print(name, type(error).__name__, error)
        continue
    found = found if isinstance(found, tuple) else (found,)
    print(name, *(shown(one) for one in found), sep=" | ")
