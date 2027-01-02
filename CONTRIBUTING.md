# Contributing

Thank you for helping. Please read the [code of conduct](CODE_OF_CONDUCT.md) first. Report a security problem [in private](SECURITY.md), never in an issue.

## Find something to do

Look for [`good first issue`](https://github.com/churtlabs/FlintTrade/labels/good%20first%20issue) and [`help wanted`](https://github.com/churtlabs/FlintTrade/labels/help%20wanted), and say on the issue that you are starting. Trying a part with your own broker account, in Practice, and reporting what you saw helps as much as code.

For anything larger than a fix, open a [feature request](.github/ISSUE_TEMPLATE/feature_request.md) first.

## Set up and check

[Developer guide](docs/DEVELOPER_GUIDE.md) has the details. In short:

```bash
cargo xtask run     # build and start the app
cargo xtask check   # format, lints, tests, WebAssembly build, licences and advisories
```

The desk has its own workspace. Check it from `apps/desk`:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked
cargo test --workspace --locked
```

A change to an order, a limit, money, a key or a sign-in needs a test that fails without it.

## Open a pull request

1. Branch from `main`.
2. Keep to one subject. Stage the files you changed by name, never `git add -A`.
3. Change the documents in the same pull request when what they say changes.
4. Open it against `main` and fill in the template.
5. Answer a review with new commits. Don't force-push.
6. When the checks pass and every conversation is resolved, a maintainer adds it to the merge queue, which checks it again on the newest `main` and squashes it into one commit.

The title becomes that commit's subject, so it must be a [Conventional Commit](https://www.conventionalcommits.org/):

```text
type(scope): summary
```

| Type | For | Example |
|---|---|---|
| `feat` | Something new for the user | `feat(desk): add a payoff chart` |
| `fix` | A fault | `fix(engine): keep the day's loss after a restart` |
| `perf` | Speed or memory | `perf(feed): reuse the decode buffer` |
| `refactor` | The same behaviour, better code | `refactor(core): one type for expiries` |
| `test` | Tests only | `test(brokers): cover a refused cancel` |
| `docs` | Documents only | `docs: explain the fixed address` |
| `ci` | Workflows | `ci: cache the desk build` |
| `chore` | Upkeep and dependencies | `chore: update serde` |
| `revert` | Undo a change | `revert: feat(desk): add a payoff chart` |

The scope is optional, lowercase, and names a crate or an area. A `!` before the colon marks a change that breaks something.

### Sign the CLA

For a pull request from a fork, sign the [CLA](CLA.md) once: comment "I agree to the CLA" on it, and sign every commit with the GPG key recorded in `.github/cla-config.yml`. The `cla.yml` workflow checks both.

### Never commit

Keys, tokens, `.env` files, IP addresses, host names, account names or numbers, balances or order numbers. Use placeholders such as `<YOUR_SERVER_IP>`. The `secrets-check` job looks for the common ones, but it can't know them all.

## Style

- Rust: `cargo fmt` and no Clippy warnings. No `unsafe`. The [developer guide](docs/DEVELOPER_GUIDE.md#rules-for-the-code) has the rules for money, time and input.
- Words people read are in British English and plain: behaviour, organise, colour, licence (noun), license (verb). Use the market's own words: lot, expiry, lakh, crore.
- The company's name is written churtlabs.

## Licence

FlintTrade is under the [AGPL-3.0](LICENSE), and so is what you contribute. A changed copy stays under it, and if you run one as a service for others you must offer them its source. We do not relicense your code without your consent. If the licence doesn't suit your use, ask in an issue before you start.
