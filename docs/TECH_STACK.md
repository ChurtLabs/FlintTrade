# Technology Stack and Dependencies

FlintTrade combines a React trading terminal, a Python backend with two Rust
extensions, and an Electron desktop shell. A native Rust app that will replace
them is in development in the same repository (`crates/` and `apps/desk`); see
[Rust workspace](RUST.md). The Next.js documentation website lives
in its own repository, [ChurtLabs/FlintTrade-Website](https://github.com/ChurtLabs/FlintTrade-Website). This guide explains what
the main dependencies do and where to find their versions.

## Where versions come from

The version families below describe the architecture. The linked manifests and
lockfiles record the exact dependency requirements and resolved versions for
the same source revision; they are the authoritative inventory. A requirement
such as `^19.2.8` or `>=3.0` is a permitted range, not the exact installed version.

| Version question | Source of truth |
|---|---|
| Which FlintTrade release is this? | [VERSION](../VERSION); this is separate from dependency versions. |
| Which Python and Node versions are supported? | [flint.toml](../flint.toml), `[requirements]`: supported minimums and development targets are separate. See [Compatibility](COMPATIBILITY.md). |
| Which JavaScript packages does each app require? | The [terminal](../packages/apps/terminal/package.json), [desktop](../packages/apps/desktop/package.json), and [design-system](../packages/core/design-system/package.json) manifests. |
| Which JavaScript versions are resolved? | [pnpm-lock.yaml](../pnpm-lock.yaml), including each workspace importer; shared overrides live in [pnpm-workspace.yaml](../pnpm-workspace.yaml). |
| Which Python versions are resolved? | [uv.lock](../uv.lock). [requirements.lock](../requirements.lock) is its frozen export for the pip installation path. Each package's `pyproject.toml` declares its direct requirements. |
| Which Rust versions are resolved? | The root [Cargo.toml](../Cargo.toml) `[workspace.dependencies]` and [Cargo.lock](../Cargo.lock); [rust-toolchain.toml](../rust-toolchain.toml) pins the toolchain. The native desk has its own [Cargo.toml](../apps/desk/Cargo.toml) and [Cargo.lock](../apps/desk/Cargo.lock). |
| Which package manager is used? | The root [package.json](../package.json) `packageManager` field pins pnpm. Installer tool downloads have separate verified pins in the [bootstrap manifest](../packages/apps/desktop/resources/bootstrap/tool-manifest.json). |

The terminal's **Settings → About** shows selected frontend dependency requirements and
links to this guide. They are declared version ranges from that build; the lockfile records exact
resolved versions. They do not
report the running backend's Python packages or the installed Electron shell.
For a reproducible dependency inventory, inspect the lockfiles at the commit
used to build that installation. The public docs follow the site's source
revision and may be newer than an installed app.

## Trading terminal and shared UI

| Dependency | What FlintTrade uses it for |
|---|---|
| React 19 and React DOM | Rendering the terminal routes, widgets, forms, and shared design-system components. |
| TypeScript and Vite 8 | Static checking, development server, and production terminal bundling. TypeScript is a build tool; the website, built in its own repository, can use a different compiler version from the terminal. |
| Tailwind CSS 4, Radix UI, shadcn/ui patterns | Styling, design tokens, and accessible interactive primitives. shadcn components are owned source files, not a single runtime package with one version. |
| FlexLayout 0.11 and FINOS FDC3 2 | Dockable panels and saved workspaces; in-process symbol linking and widget intents. |
| Lightweight Charts 5 | Price charts through FlintTrade's shared chart runtime and theme. [TradingView attribution](REFERENCES.md) is also visible in About. |
| FINOS Perspective 3, Glide Data Grid 6, TanStack Table 9 | Portfolio pivot analytics, canvas grids, and headless sortable/filterable tables respectively. |
| Zustand 5, Jotai 2, TanStack Query 5 | UI/derived state, streaming quote atoms, and cached REST responses respectively. See the [state boundaries](ARCHITECTURE.md#state-architecture). |
| React Router 8, React Hook Form 7, Zod 4 | Route loading, form state, and runtime validation. |
| Three.js, React Three Fiber, Drei, Plotly | Specialist 3D and analytical visualisations. Shared standard charts use FlintTrade's design-system primitives. |
| Lucide React, Framer Motion, date-fns | Icons, interface motion, and date formatting/calculations. |

Direct requirements are in the [terminal manifest](../packages/apps/terminal/package.json)
and [shared design-system manifest](../packages/core/design-system/package.json).

## Python backend, data, and integrations

| Dependency | What FlintTrade uses it for |
|---|---|
| Python, Flask, Waitress | Backend services, HTTP routes, and the local WSGI server. Flask extensions provide CORS handling and request limits. |
| Pydantic, httpx, websockets | Validated data models, outbound HTTP clients, and streaming WebSocket connections. |
| SQLite, DuckDB | Transactional local state, and analytical queries with columnar/Parquet data, respectively. SQLite is provided by Python's standard library. PyArrow is only in the core package's optional `migration` extra. |
| `flinttrade_native`, `tick_engine` | FlintTrade's own Rust extensions, built with maturin: indicators, option and order maths, sessions, the journal and watchlist stores, and the tick-level backtest engine. |
| NumPy, pandas, SciPy | Numerical arrays, historical-data processing, numerical statistics, and backtest analytics. |
| filelock | Cross-process coordination for workspace migrations, provisioning, and local configuration/service state. Owner-validated lock subclasses preserve the lock file and check its ownership. |
| python-dotenv | Optional repository `.env` fallback for contributor/server configuration; desktop startup does not load this fallback. |
| structlog and Sentry SDK | Structured service logs and configured error reporting. |
| argon2-cffi, cryptography, PyJWT, pyotp | Password hashing, encrypted credential storage, signed authentication tokens, and time-based one-time passwords. |
| DhanHQ, Upstox, Kotak Neo, Groww SDKs | Native broker integration adapters. An SDK upgrade does not establish live-order readiness; broker capabilities and order-safety gates remain separate. |
| Perpetual (Rust), CatBoost, joblib | Model training, inference, and model persistence for analysis/signals. The signal model, strategy selector and strategy tuner train with the Rust crate `perpetual` through `flinttrade_native` (it replaced LightGBM); CatBoost trains the stock advisor. The AI package's optional `ml` extra adds scikit-learn and Optuna support, and onnx, onnxmltools and skl2onnx, which write an ONNX copy of the advisor and the forest for the Rust scorer ([docs/RUST.md](RUST.md#model-copies-of-saved-models)). |
| pypdf | PDF ingestion for the optional AI `rag` extra. The vector store uses local SQLite/NumPy; local model execution uses the managed Ollama service. |
| Sentence Transformers | Optional in-process text embeddings through the RAG provider's `SentenceTransformer.encode` adapter. Its requirement is listed in the supplemental `requirements.txt`, outside the frozen workspace installation. |

Start with the [core manifest](../packages/core/core/pyproject.toml),
[gateway manifest](../packages/integrations/gateway/pyproject.toml), and
[AI manifest](../packages/services/ai/pyproject.toml). The
[package map](DEVELOPER_GUIDE.md#1-repository-layout) identifies the remaining
services. Optional extras are distinct from the default runtime installation.
The supplemental [requirements.txt](../requirements.txt) is not the frozen
installation manifest: setup uses `uv.lock` or its `requirements.lock` export.
Updating its Sentence Transformers requirement does not install that provider in
the normal workspace; it must already be available when explicitly selected.

## Desktop, website, and native processing

| Surface | Dependencies and purpose | Direct requirements |
|---|---|---|
| Desktop | Electron provides the sandboxed native window, tray, and local source lifecycle. Electron Builder creates installers; archive and signature libraries support verified bootstrap/update handling. | [Desktop package](../packages/apps/desktop/package.json) |
| Website | Next.js 16 and React 19 serve the public site. Fumadocs renders repository docs; MCP libraries expose the read-only documentation/contribution interface. | Its own repository, [ChurtLabs/FlintTrade-Website](https://github.com/ChurtLabs/FlintTrade-Website) |
| Tick engine | Plain Rust engine; PyO3 bindings expose it to Python as `tick_engine`. Rayon provides parallel processing; thiserror defines Rust errors. | [Engine crate](../crates/backtest/Cargo.toml) and [bindings crate](../crates/backtest-py/Cargo.toml) |
| Rust core and stores | `rust_decimal` for exact money, `time` for IST dates, `serde` for data, `rusqlite` and DuckDB for storage. PyO3 exposes the core and the SQLite stores to Python as `flinttrade_native`. | [Workspace](../Cargo.toml), [core](../crates/core/Cargo.toml), [store](../crates/store/Cargo.toml), [bindings](../crates/py/Cargo.toml) |
| Rust host | hyper and tokio serve port 5100 in front of Flask in source checkouts; Upstox's official `upstox-rust` SDK runs the market data connection. | [Host crate](../crates/host/Cargo.toml) |
| Native desk (in development) | NSH draws the screens inside GPUI Kit windows on GPUI Fast; `tray-icon` provides the tray. | [Desk workspace](../apps/desk/Cargo.toml) and [its README](../apps/desk/README.md) |

The desktop shell and the managed source checkout update separately. Updating
JavaScript or Python source dependencies does not update an already installed
Electron shell. See [Desktop App](DESKTOP.md).

## Development dependencies and maintenance

Vitest and Testing Library test TypeScript/React behaviour; Playwright exercises
browser workflows. pytest and its plugins test Python; Ruff checks Python style
and correctness; ESLint checks frontend code. rustfmt, Clippy, cargo-nextest and
cargo-deny check the Rust workspace. These tools support development
and CI rather than broker connectivity or strategy execution.

[Dependabot configuration](../.github/dependabot.yml) covers JavaScript, Python,
the root Rust workspace, and GitHub Actions. The desk's own lock is updated by
hand. Review a proposed bump against the owning package and
its actual call sites, keep the manifests and lockfiles consistent, and run the
relevant checks described in [CI](CI.md). A major upgrade can require code or
configuration changes even when the lockfile resolves successfully.

When a dependency changes, update this guide if its role or version family has
changed, and regenerate the dependency notice:

```bash
python scripts/generate-notice.py
```

[notice](../notice) contains project attribution; [notice.generated](../notice.generated)
records lockfile fingerprints. Dependency licences remain with their respective
authors. Historical release notes describe the versions shipped at that time.
