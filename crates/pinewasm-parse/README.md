# PineWASM's parser

`pinewasm-parse`, `pinewasm-syntax` and `pinewasm-span` are copied from
[PineWASM](https://github.com/artificial-intelligence-edge/PineWASM) at commit
`7232121b02a50c4ef236cb0c03e45f62126c7e39`. FlintTrade's dependencies must come
from a registry or from this repository, and PineWASM is not on crates.io.

Copyright (c) 2026 PineWASM contributors. Licensed under the GNU Affero General
Public License, version 3.0 only: see [LICENSE](../../LICENSE).

TradingView® and Pine Script® are trademarks of TradingView, Inc. PineWASM and
FlintTrade are independent of TradingView.

## What differs from the original

- The code is laid out with this repository's rustfmt settings, and four lines
  are written as this repository's lints ask.
- The proof tool's entry points (the `aeneas` feature) are left out.
- `src/tests.rs` is left out, because its snapshots need another library, and so
  is one test that reads every example script in PineWASM's repository. The
  other tests are kept and use the standard `assert_eq!`.
- The manifests are this repository's.

To update, copy the three `src` folders again, make the same changes, and record
`crates/strategy-import/tests/pine/trades.json` with the same commit.
