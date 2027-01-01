# Checks and continuous integration

Use the affected gate while editing and the exhaustive gate before pushing. Both use the cross-platform task runner:

```text
python scripts/ft.py check
python scripts/ft.py check --full
```

`check --dry-run` prints the selected commands without running them. `--base <ref>` changes the comparison base; the default is `origin/main`. The comparison includes committed branch changes, staged changes, unstaged changes and non-ignored untracked files. A missing base or an uncertain change selects every surface. Refresh `origin` before relying on the branch comparison.

## Local feedback

Focused Python paths and pytest flags are accepted directly:

```text
python scripts/ft.py test-fast packages/integrations/gateway/tests/test_rate_limiter.py
python scripts/ft.py test packages/services/journal/tests/ --workers 2
```

The default Python worker count is at most four and never exceeds the available CPU count. Set `FLINTTRADE_TEST_WORKERS` or pass `--workers`; use `--workers 0` for serial debugging. The runner only adds xdist arguments when the selected interpreter has the plugin. Normal timeout, import-mode and strict-marker safeguards remain enabled. Focused paths retain the repository pytest configuration and workspace isolation unless you explicitly select another configuration. The default `test` command still runs every Python test directory and the Rust tick engine's suite (`flinttrade-backtest`) when Cargo is available; explicit Python paths and display-only commands avoid an unrelated Rust run.

Pytest subprocesses cap numerical-library threads at one per worker. This avoids nested OpenMP/BLAS pools competing with xdist; application training settings are unchanged. With the same three real LightGBM tests and four pytest workers, the October audit measured 50.65 seconds with default native pools and 1.01 seconds with these limits.

Affected checking conservatively runs all Python package tests for Python, terminal, design-system and desktop changes: Python contracts inspect frontend clients and fixtures, and desktop bootstrap helpers are Python. Documentation changes run repository/script invariants. Runtime Markdown, including AI skills and prompts, keeps its package checks. Core API, gateway and execution-engine changes also select the terminal's contract checks. Unknown files, new packages, root tests, shared manifests, lockfiles and build/installation scripts select every surface.

Cross-surface source contracts retain their consumers: `docs/INVENTORY.md` selects terminal checks, and attribution files select the licence and dependency checks.

The public website lives in [churtlabs/FlintTrade-Website](https://github.com/churtlabs/FlintTrade-Website) and runs its own typecheck, tests and build there. It builds from this repository's `main` by default, and its daily scheduled run catches a change here that breaks it.

`check --full` includes the whole pytest tree, Ruff, the Rust tick engine's tests when Cargo is installed, terminal lint/full Vitest/typecheck/build, desktop tests/typecheck and the secrets scan. Required tools failing or missing makes the gate fail. App suites run sequentially to avoid competing for memory. Terminal typechecking runs once through its build command. `make full-check` is the POSIX alias for this same exhaustive gate.

Neither gate runs the rest of the Rust checks. For a change under `crates/` or `xtask/`, also run `cargo xtask check` (rustfmt, Clippy, tests, the WebAssembly build and cargo-deny; see [Rust workspace](RUST.md#checks)). The desk in `apps/desk` has its own workspace and is checked from that folder.

Dependency-selected gates also run the offline HTTP cache contract against every installed pnpm copy. Install the frozen workspace with the repository-pinned package manager before checking; lock metadata alone does not prove that a dependency patch was applied.

The output distinguishes affected checks from exhaustive verification. Passing affected checks does not satisfy the full local pre-push gate. Python is verified in the repository virtualenv. TypeScript and platform-specific results from one development machine are supporting evidence; CI and native contributor runs remain necessary for cross-platform claims.

## Checks paused during the Rust rewrite

FlintTrade is being rewritten in Rust, so since 29 December 2026 pull requests and the merge queue leave out the checks that only cover the Python and React code being replaced. One switch controls this: `paused` in `.github/paused-checks.json`.

| Paused | Still runs |
|---|---|
| The four terminal widget lanes, with their browser journeys | `node-core-tests`: the terminal's types, lint, core tests, order and trading widgets, and build |
| The Electron desktop suite | Every Rust check, including the desk |
| Terminal screenshots and accessibility checks | Repository, installer and script tests (`python-invariants`), secrets scan and supply-chain audits |
| Python tests listed under `python_paused`: AI, backtesting, screeners, indicators, history, tick capture, webhooks, Telegram, copy trading, reports and settings | Python tests for orders, limits, exits, the kill switch, broker accounts and keys, sign-in, charges, Practice, the journal and backups |

A test file that no `python_paused` pattern names still runs, so a new test is never paused by accident. A change to Rust alone runs the Python tests under `python_for_rust_changes`: the bindings, the order, safety, Practice and broker rules that call Rust, and the shared database formats. A change to Python itself, or to the binding crates, runs every Python test that is not paused.

The weekly Test run (Sunday 04:00 UTC) and any manual run ignore the switch and run everything. They do not block a merge; they show what needs repair before the checks return.

**To bring the checks back**, set `paused` to `false`. Do this in the last phases before the release version is pinned. Nothing else needs to change, and the pull request that does it runs every check. Do not add an order, limit, exit, kill switch, key, sign-in, charge or backup test to `python_paused`; `tests/test_check_changes.py` holds the main ones in place. The local `check` command ignores the switch.

## PR selection and required checks

The Test workflow has no path filter on its pull-request trigger, so every non-draft PR targeting `main` or `dev` creates the required contexts. Selection happens inside the workflow using `scripts/check_changes.py`, the same classifier as the local runner. Renames include both paths and deleted files remain visible. Unresolvable comparisons and unknown paths run every surface.

The table shows the work with nothing paused.

| Change | PR work |
|---|---|
| Documentation | Repository/script invariants and secrets scan |
| A known Python leaf package | All Python package suites plus repository/script invariants and secrets |
| Core API, gateway or execution engine | Python package suites and terminal contracts/tests/build |
| Terminal or shared design system | Terminal checks, Python contracts/package suites, repository/script invariants and relevant visual checks |
| Desktop shell | Desktop checks and package verification, Python/bootstrap suites and repository/script invariants |
| Rust compiled into the Python app (`crates/core`, `store`, `automation`, `view`, `backtest`, `py`, `backtest-py`; `packages/core/native`, `packages/core/ticks`) | Rust checks, golden contracts and Python package suites, including binding contracts |
| Other Rust (`apps/`, `xtask/`, and crates the Python app doesn't load, such as `host`, `brokers`, `feed`, `studio` and `golden`) | Rust checks, golden contracts and repository/script invariants |
| The desk (`apps/desk`) or a crate it uses | The desk checks as well |
| Root tests (`tests/test_*.py`), `supply-chain/` files and workflows that Test does not use | Repository/script invariants and dependency assurance; the desk checks as well for `desk.yml` |
| Dependencies, shared configuration, shared test helpers, `test.yml`, installation scripts or unknown paths | Every selected surface; dependency assurance also runs |

All repository and Python script tests run in `python-invariants` on every non-draft PR. Documentation guards, install/frozen-lockfile rules, catalogue/count pins and workflow-coverage guards remain present even on docs-only changes.

Python package tests run across eight shards in the `python-shards` matrix. `scripts/pytest_shard_durations.json` records how long each test file took in CI, and whole files are placed longest first onto the least loaded shard, so the shards finish close together. Every collected test lands in exactly one shard; a file missing from the record is charged a small default per test and still runs. Within a shard, `--dist worksteal` lets an idle worker take tests queued behind a slow file. Each shard keeps xdist workspace isolation, frozen installation, optional ML compatibility tests, strict markers and watchdog timeouts, and uploads a JUnit artefact. Refresh the record from one full run's artefacts with `python scripts/update_shard_durations.py python-*.xml` when the shards drift apart.

The shards wait for `changed-surfaces`, which says how many are needed: eight for every test, six while the old-code checks are paused, one for a change to Rust alone, and none when Python is not selected.

The required `python-tests` context stands for `changed-surfaces`, `python-invariants` and every shard. A failed classifier, malformed selection, failure, cancellation or unexpected skip makes it fail. It starts only when the others have ended, because GitHub runs a limited number of jobs at once: a job that waited for the others inside a runner would hold up the very jobs it waits for.

Rust changes run up to three jobs, and a merge needs all of them: the required `rust-ticks-tests` context fails unless every selected one succeeded. It keeps its old name because branch protection requires it. `rust-workspace` runs rustfmt, Clippy, the workspace tests (the tick engine's included), cargo-deny and a WebAssembly build of `flinttrade-core` and `flinttrade-view`. `golden-contracts`, which also runs for Python changes, starts a fresh backend behind the Rust host and replays the recorded HTTP exchanges against it. The desk is outside that workspace: Test calls `desk.yml` when `apps/desk` or a crate it uses changes. A merge queue group skips the desk's release build and start-up run, which its pull request has already passed.

A pull request or merge queue run can read a build cache only from its own branch or from main, and Test does not run on main. `rust-cache.yml` therefore compiles the dependencies there, and `rust-workspace`, `golden-contracts` and the Python jobs read the result without saving their own. The `CARGO_*` variables are part of the cache key, so change them in both files; `tests/test_rust_cache_workflow.py` checks that. The repository's caches share 10 GB, and GitHub drops the least recently used when they pass it. The desk's cache is therefore saved only on main too: do not save a large cache from a pull request.

The Python jobs keep each test's temporary files in memory (`/dev/shm`), because the databases under test sync to disk on every commit, and delete them when the test passes.

The existing required terminal, widget, Rust, Electron and secrets check names remain intact. An unrelated surface is skipped at job level. The Python aggregate remains reachable even when the classifier fails. Do not add a PR-level path filter to Test: omitted required contexts can block merging.

The Playwright infrastructure checks and selected browser journeys run at the end of `node-widget-tests-3`, reusing its dependency install instead of queueing for a separate runner. Terminal suites retain one worker per lane and cover every test file exactly once. Analysis, routes and components are spread across the existing widget runners instead of concentrating in one job. TradeIdea runs as an isolated 4 GiB step: the October audit measured its 14 tests at 316 MiB peak memory, so the former OOM exclusion is removed.

Merge queue groups run the surfaces the group's changes select, with the same classifier as pull requests. A change only to Rust code that the Python app doesn't load (the desk, the brokers, the host, the feed, Studio and the models) skips the Python suites; a change to a crate compiled into the Python app (`scripts/check_changes.py`'s `python_loaded_crates`) still runs them. Pushes to main run no Test workflow: the merge queue has already checked the exact code that lands. Dev pushes, weekly Test runs and manual Test dispatches run the exhaustive selected surfaces. Cross-platform Python, target-version canaries, the Rust extension wheels and native desktop packages remain in the weekly/manual cross-platform workflow.

## Workflow inventory

| Workflow | Purpose and scheduling |
|---|---|
| `test.yml` | Required quality checks; affected non-draft PRs and merge queue groups, exhaustive dev pushes, weekly Sunday 04:00 UTC and manual runs |
| `supply-chain.yml` | Python, Rust and Node audits on every non-draft PR; scoped dependency PR assurance; exhaustive merge queue groups, main/dev pushes, weekly Monday and manual runs; native install/ACL smoke remains weekly/manual |
| `rust-cache.yml` | Compiles the Rust dependencies on main when a manifest, the lockfile or the toolchain changes, and daily when the saved build is missing, so Test runs can reuse them |
| `codeql.yml` | GitHub's code scan of every language, nightly at 02:00 in India on main and on manual runs; blocks nothing. It replaces CodeQL's default setup, which must stay off in the repository settings |
| `cla.yml` | CLA GPG binding for pull requests from forks, on `pull_request_target` so the base branch's copy always runs; checks out the base branch only and never runs the fork's code |
| `desk.yml` | The native desk: rustfmt, Clippy, tests, cargo-deny on its own lock, a release build and a start-up run on Linux, for PRs, merge queue groups (both through `test.yml`) and main pushes that touch `apps/desk` or the crates it uses. Every Sunday at 03:00 in India, and on a manual run, the desk and the root workspace are also tested on macOS and Windows, and the workspace on Ubuntu 22.04. A failure there blocks no merge |
| `speed.yml` | Every night on main, and by hand: builds the Linux installers and measures start time, memory, idle processor use, download size, one backtest, Practice orders, a price through the engine and the option chain (`scripts/measure-desk.py`). Fails when a figure is more than 20% worse than the last good one. A manual run with `accept` takes its figures as the new good ones |
| `visual-a11y.yml` | Advisory terminal screenshots and axe checks for relevant non-draft PRs and main/dev pushes, unless paused; manual baseline regeneration |
| `nightly-cross-platform.yml` | Weekly/manual macOS, Windows and Linux tests, toolchain-target canaries, native wheels and native desktop package smoke |
| `native-wheels.yml` | Builds and import-checks the two Rust extensions (`tick_engine`, `flinttrade_native`) as wheels for each desktop platform. Called by `desktop-release.yml` and the weekly cross-platform run, or run by hand; publishes nothing |
| `desktop-release.yml` | manual dispatch only; a release does not start it. A maintainer supplies the immutable release tag and expected commit SHA. Builds the four Electron installers with the wheels from `native-wheels.yml` inside, verifies their packaged contract and publishes them with `SHA256SUMS.txt` only to an empty release target. Without a tag it only uploads build artefacts. The macOS app is signed and notarised only when the complete Apple secret sets are present, otherwise it is sealed ad hoc; the workflow has no Windows signing step. |
| `pr-title.yml` | Checks that each pull request title follows Conventional Commits (`type(scope): summary`); the title becomes the squash-merge subject on main |
| `safety-notices.yml` | A push to main that changes `crates/update/data/safety-notices.json`: signs where the file was made and puts it on the `safety-notices` branch, which installed copies read every half hour. Renaming it stops those warnings |
| `rule-files.yml` | A push to main that changes `crates/core/data/orders`: packs the order rule and charge tables, signs where they were made, and puts them on the `rule-files` branch, which installed copies read. Renaming it stops those updates |
| `release-please.yml` | Conventional-Commit release/version automation: brings the release pull request up to date daily at 01:30 in India or on a manual run, not after every merge, because each update starts all of its checks again. Run it by hand just before merging that pull request. Merging it creates the release, which starts `desk-installers.yml` only |
| `refresh-vuln-snapshot.yml` | Weekly/manual offline vulnerability-snapshot refresh |
| `status-report.yml` | Weekly/manual repository-health report |
| `site-deploy.yml` | Rebuilds the website (churtlabs/FlintTrade-Website) and puts it online on Cloudflare when docs, READMEs, the design system, the terminal or the install scripts change on main; builds without going online when the `CLOUDFLARE_API_TOKEN` secret is not set |
| `key-freshness.yml` | Scheduled upstream signing-key assurance and relevant pin changes; the offline expired/revoked-key guard also runs in Test |
| `toolchain-freshness.yml` | Scheduled/manual and relevant toolchain-version checks. The managed Ollama pin is advisory: it warns, and does not fail, once it trails the latest stable release by more than two minor versions. |
| `broker-sdk-freshness.yml` | Daily/manual broker SDK drift checks |
| `rules-freshness.yml` | Weekly/manual look for our figures on the pages the order rules and charges come from; keeps one issue open while a page needs a person to read it again |

Supply Chain retains Python/Rust/Node audits, licence/provenance checks, NOTICE and lock drift, frozen/hashed-install enforcement and external-contributor CLA binding. Changes to installation/build support files select assurance even if the lockfiles are unchanged. The Python, Rust and Node audits run on every non-draft PR as well as in the merge queue, on protected-branch pushes and scheduled runs, so a new upstream advisory shows up on the next PR. cargo-deny is the only Rust advisory check; its rules and dated exceptions are in `supply-chain/cargo-deny-advisories.toml`.

Electron Linux directory verification has one authoritative Test lane: bootstrap-manifest verification, full desktop tests/typecheck, bundling, required native promotion harness, packaging and packaged-security verification. Removing the duplicate Supply Chain packaging lane preserves this union and its weekly/manual coverage.

Visual checks remain advisory while `VISUAL_AXE_GATE` is `0`; they do not prove application state or network behaviour. Manual baseline updates commit only after successful regeneration. Reticle verifies running user flows when application behaviour changes; CI/tooling-only changes do not require an unrelated UI session.

Dependency version PRs remain grouped across the week, with at most two open version PRs per ecosystem. Security updates remain separately enabled. Test and Supply Chain cancel only superseded pull request runs. Pushes to dev queue in one group per ref. Test does not run on main pushes; each Supply Chain run on main gets its own group, so a later push never replaces a queued one. Draft PRs skip runnable quality jobs until marked ready for review.

## Verification and review

Use Conventional Commits, stage explicit files, and keep the full pre-push gate. Never push or merge without explicit maintainer permission; never bypass hooks.

Workflow changes must retain timeouts, least-privilege permissions, pinned actions and frozen installs. Frequent checks remain Linux-only; expensive native runners belong on weekly/manual workflows. `tests/test_workflow_policy.py`, `test_required_check_reachability.py`, `test_check_changes.py`, `test_check_workflow_efficiency.py` and the Python/Vitest partition guards enforce these contracts.

Run the focused policy checks after editing workflow selection:

```text
python scripts/ft.py test-fast tests/test_workflow_policy.py tests/test_required_check_reachability.py tests/test_check_changes.py tests/test_check_workflow_efficiency.py tests/test_pytest_sharding.py tests/test_ci_vitest_shard_coverage.py
```

A shard failure is investigated using the named test and uploaded JUnit evidence. An unexpected skip is a failure to schedule required work, not a passing test. Do not weaken an assertion, timeout or safety guard to get a green result.

Time-balanced shards and focused invariant lanes keep the per-push suite inside the hosted job budget. Local timings do not establish GitHub runner timings.

Hosted runners are shared across every open pull request, so most of a run's wall time is spent waiting for a free runner rather than running tests. Pull request runs of Test, Supply Chain, Desk, Visual and accessibility, and PR Title cancel when a newer commit arrives on the same branch, which frees runners for the newest code. Those workflows' pushes to main and dev are never cancelled, so every protected commit keeps a complete result.
