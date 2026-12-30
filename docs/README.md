# FlintTrade Documentation

Welcome to the FlintTrade documentation. FlintTrade is a beta-stage trading
workspace with evidence-gated native broker contracts and a local Practice sandbox.

This folder is the single source of truth for everything outside the source
code itself. FlintTrade is being rewritten as one native Rust app: these pages
cover today's Python and React app unless they say otherwise, and
[RUST.md](RUST.md) covers the rewrite. If you are reading FlintTrade for the first time, start with the
[User Guide](USER_GUIDE.md) to run it locally as trading software or the
[Developer Guide](DEVELOPER_GUIDE.md) to extend it. Everything else here is
reference material you reach for when a specific question arises.

## Independence & attribution

FlintTrade owns its backend and gateway. Attribution for adapted modules remains
in the repository notice and source headers.

## Index

| File | Audience | One-line description |
|---|---|---|
| [README.md](../README.md) | Everyone | Repository landing page. |
| [DISCLAIMER.md](../DISCLAIMER.md) | Everyone | Beta-stage, no-advice, trading-risk, and user-responsibility notice. |
| [INVENTORY.md](INVENTORY.md) | Everyone / Contributor | Build-status inventory — what is (a) built & working, (b) built but untested, (c) referenced but not built. |
| [DESKTOP.md](DESKTOP.md) | User / Operator | End-user desktop app install, uninstall, configuration, and local build guide. |
| [INSTALL-DESK.md](INSTALL-DESK.md) | User / Operator | The native desk's unsigned installers: check, install, update in place and roll back. |
| [USER_GUIDE.md](USER_GUIDE.md) | User / Operator | Install, configure local integrations, and walk through every workspace. |
| [DEVELOPER_GUIDE.md](DEVELOPER_GUIDE.md) | Contributor | Repo layout, dev environment, tests, build, how to add a widget / strategy / broker. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Contributor | Component diagrams, data flow, mode system, package dependency graph. |
| [TECH_STACK.md](TECH_STACK.md) | Everyone / Contributor | Dependency purposes, version sources, and the in-app build information. |
| [RUST.md](RUST.md) | Contributor | The Rust workspace: crates, rules, checks, and what has moved from Python so far. |
| [Native desk](../apps/desk/README.md) | Contributor | The Rust desk in development: how to run it from source, its widgets and windows. |
| [desk-settings.md](desk-settings.md), [desk-data.md](desk-data.md), [desk-brokers.md](desk-brokers.md), [desk-journal.md](desk-journal.md), [desk-automation.md](desk-automation.md), [desk-studio.md](desk-studio.md) | Contributor | What each React screen became on the native desk: kept, merged, cut, or left for later. |
| [REMOTE.md](REMOTE.md) | Operator / Contributor | Remote access over Tailscale: pairing devices, what a remote device may do (Live refused), limits, and the later headless server's vault. |
| [API.md](API.md) | Integrator | FlintTrade `/ft-api/v1/*` reference, native broker contracts, auth model. |
| [WEBHOOKS.md](WEBHOOKS.md) | Integrator | Signed webhook endpoints: URL, signature, body, and responses. |
| [SYMBOLS.md](SYMBOLS.md) | Integrator / User | Index, equity, futures, and option symbol format. |
| [FAQ.md](FAQ.md) | Everyone | Install, Practice, brokers, static IP, and licence answers. |
| [COMPATIBILITY.md](COMPATIBILITY.md) | Operator / Contributor | Supported brokers, exchanges, operating systems, and Python / Node versions. |
| [ORDER_SAFETY.md](ORDER_SAFETY.md) | Operator / Contributor | Audit logging, rate limits, retention, and kill-switch design notes. |
| [ORDER_SAFETY_RUST.md](ORDER_SAFETY_RUST.md) | Contributor | Every order-safety rule checked against the Rust code: the function, the test, and what is missing. |
| [BROKER_AND_EXCHANGE_RULES.md](BROKER_AND_EXCHANGE_RULES.md) | Operator / Contributor | Dated exchange, broker, and product order rules checked before an order is sent. |
| [CI.md](CI.md) | Contributor | How the GitHub Actions pipeline runs, what each job covers, and how to read CI failures. |
| [REFERENCES.md](REFERENCES.md) | Everyone | Public attribution and project influence notes. |
| [releases/](releases/) | Everyone | Per-version release notes (chronological). |
| [setup/](setup/) | Contributor / Operator | Platform setup plus upgrade, static IP, email, and backup notes. |
| [GLOSSARY.md](GLOSSARY.md) | Everyone | Shared product vocabulary. |
| [product-modes.mdx](product-modes.mdx) | User / Contributor | Practice and Live are the session Modes. Connected (read) is a broker status. In that state FlintTrade reads the account and places no orders. Example is sample data, versus Sample / Unavailable / Live / Stale provenance, and Home versus Trade ownership. |
| [screenshots/](screenshots/) | Documentation | UI screenshots referenced from user-facing docs. |

## Two-column quick links

### For users and operators

- **[User Guide](USER_GUIDE.md)** — installation, optional broker connection, sandbox workflow, Live-mode safeguard verification, workspace tour, settings reference, and troubleshooting.
- **[FAQ](FAQ.md)**: install, Practice, brokers, static IP, and licence answers.
- **[Upgrade](setup/upgrade.md)**: update a one-line install, and what happens to your workspace.
- **[Desktop App](DESKTOP.md)** — native app download, install, uninstall, workspace configuration, and local build instructions.
- **[Disclaimer](../DISCLAIMER.md)** — required reading before connecting a broker, switching to Live mode, or enabling order-capable automation.
- **[API reference](API.md)** — only relevant if you want to script against FlintTrade from outside.
- **[Compatibility matrix](COMPATIBILITY.md)** — broker adapters, exchange segments, operating systems, and Python / Node versions.
- **[Order safety notes](ORDER_SAFETY.md)** — audit retention, rate limits, kill-switch behaviour.
- **[Release notes](releases/)** — what changed in each version, in plain English.

### For developers (contributors and integrators)

- **[Developer Guide](DEVELOPER_GUIDE.md)** — repo layout, dev environment setup, running tests, building, adding widgets / strategies / broker adapters, code style.
- **[Architecture](ARCHITECTURE.md)** — Mermaid diagrams, component map, data-flow model, mode-system state machine, WSGI prefix-strip explanation.
- **[Technology stack](TECH_STACK.md)** — what each major dependency does, where its version is recorded, and how dependency updates are reviewed.
- **[CI and quality contract](CI.md)** — how the per-push pipeline is shaped, how to interpret failure logs, how the nightly cross-platform matrix works.
- **[Setup guides](setup/)** — pick the file that matches your operating system, follow it end-to-end, you should have a green test run inside an hour.
- **[Static IP](setup/static-ip-setup.md)**, **[Email](setup/email.md)**, **[Backup](setup/backup.md)**, and **[Problem reports](setup/problem-reports.md)** — operator notes for broker access, recovery email, the encrypted workspace backup, and what a problem report holds.
- **[Glossary](GLOSSARY.md)** — shared product vocabulary.
- **[References](REFERENCES.md)** — public credit and attribution notes.
- **[Roadmap](../ROADMAP.md)** — what works today, what is in progress, and what comes next.

## Conventions used in this folder

- **British English** throughout (Indian standard).
- **Relative links** between docs files. No absolute GitHub URLs unless the
  link genuinely points to an external resource.
- **Code blocks** use language hints (`bash`, `python`, `typescript`, `json`)
  so syntax highlighting renders correctly on GitHub and on most editors.
- **No personal information** — no hostnames, IPs, hardware specs, broker
  account numbers, fund amounts, or order IDs appear in committed docs.

## Where the source code lives

The repository is a monorepo with 18 package surfaces: 13 Python packages,
2 applications (`packages/apps/terminal` and `packages/apps/desktop`), 1 shared
TypeScript design-system package, and 2 Rust/PyO3 packages
(`packages/core/ticks`, built from `crates/backtest-py`, and
`packages/core/native`, built from `crates/py`). The Rust crates are under
`crates/`, and the native desk is under `apps/desk`. The public website lives in its own repository,
[churtlabs/FlintTrade-Website](https://github.com/churtlabs/FlintTrade-Website), and publishes these docs. See
[ARCHITECTURE.md](ARCHITECTURE.md) for the package dependency graph and
[DEVELOPER_GUIDE.md](DEVELOPER_GUIDE.md) for the package-by-package map.

## Contributing to the docs

The documentation is treated as a first-class deliverable: docs ship in the
same pull request as the feature or fix they describe. If you change a public
API surface (a `/ft-api/v1/*` endpoint, a widget contract, a strategy template
interface), the matching section of [API.md](API.md) or
[DEVELOPER_GUIDE.md](DEVELOPER_GUIDE.md) must be updated in the same commit.

If you spot a typo, a stale code sample, or a broken link, open a pull request
with the fix — small docs PRs are very welcome and merge fast.
