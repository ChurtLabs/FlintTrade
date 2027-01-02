# TradingView's own trades

`candles.csv` holds 2,000 hourly EURUSD candles from 2 January 2022 (opening
time in seconds, open, high, low, close), and each other `.csv` the "List of
trades" TradingView gave for the script of the same name on them.

They are shortened from the reference data in
[PyneCore](https://github.com/PyneSys/pynecore) (`tests/t01_lib/t30_strategy`,
commit 0314bc64f65d), Copyright 2024-2026 PYNESYS LLC, under the Apache License,
Version 2.0: later candles and trades and some columns are left out. Powered by
PyneSys (https://pynesys.io). The scripts are the ones TradingView ships with,
and PyneCore's tests of slippage, written in Pine from PyneCore's Python.

No program of PyneCore's is used here.
