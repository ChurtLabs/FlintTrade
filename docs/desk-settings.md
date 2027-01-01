# Desk Settings: what moves from the React page

Phase 7 moved the panels the keep and merge list leaves into the native desk, one
at a time. Settings was the first. This page lists every section and setting on the
React Settings page (`packages/apps/terminal/src/routes/SettingsRoute.tsx` and the
19 sections in `tools/Settings/settingsConfig.ts`), with what happens to each.

**Keep:** the setting stays and has a native home. **Merge:** it joins
something the desk already has, or moves into another panel. **Cut:** it is
not rebuilt. The reasons quote the approved plan's keep, merge and cut list,
where the row for the React page itself reads "19-section Settings, profile
manager: Merge, one settings panel behind the profile menu".

The desk reads the engine on this computer over the host's loopback HTTP API,
signed in with the same session the React terminal uses (see
[The desk's link to the engine](RUST.md#the-desks-link-to-the-engine)). Settings
only reads over the link. System was its first user: when signed in it shows
the engine's health, order latency by broker and the audit log. Every setting
the engine owns is still listed in the native panel, read only, marked **Set in the
engine for now**, and is shown as waiting on the host below; System shows the
same words when the desk is not signed in. Nothing in the native panel changes
how or whether an order is sent, and Live stays locked with no control to unlock
it.

## The React page is frozen

From this change on, the React Settings page takes fixes only. New settings go
to the native panel in `apps/desk` (see the desk's
[README](../apps/desk/README.md#settings)). The React page keeps working as it
does until Phase 10 removes the React terminal.

The React Monitoring section (`tools/Settings/MonitoringSection.tsx`), its
connection panel (`ConnectionStatusPanel.tsx`) and the observability screen
(`admin/observability/ObservabilityDashboard.tsx`) are frozen the same way:
their health figures, latency by broker and audit trail now show in the desk's
System panel.

## The native panel

Settings opens from the profile menu (the round initial at the right of the top
bar), the Tools menu, the tray menu or Ctrl+, (Cmd+, on a Mac). Its sections, in
four groups:

| Group | Section | Owner |
|---|---|---|
| Account | Profile | Desk |
| Account | PIN lock | Desk |
| Account | Security | Engine, read only |
| Preferences | Appearance | Desk |
| Preferences | Shortcuts | Desk |
| Preferences | Sounds | Desk |
| Preferences | Window | Desk |
| Trading | Risk and safety | Desk (order gate, read only) and engine |
| Trading | Practice | Engine, read only |
| Trading | Brokers | Engine, read from it once signed in |
| Data and system | Data | Desk files and engine |
| Data and system | System | Desk (graphics) and engine |
| Data and system | Backup | Engine, changed here |
| Data and system | Updates | Engine, changed here |
| Data and system | Problem reports | Engine, changed here |
| Data and system | Logs | Desk |
| Data and system | About | Desk |

## Inventory

| React section | Setting | Call | Where it goes | Reason (plan) |
|---|---|---|---|---|
| Profile | Display name | Merge | Profile: name shown in the profile menu, up to 40 characters, saved in `desk-settings.json` | One settings panel behind the profile menu |
| Profile | Session mode chip | Merge | Profile: the mode in effect (Practice, or none) and Live orders shown as locked | What only FlintTrade has: the Mode chip, the Live lock |
| Profile | Gateway connected | Merge | System: broker sessions signed in, read from the engine | Latency and observability: a small System panel |
| Profile | Lock now | Keep | Profile and the profile menu: Lock (with a PIN) | Vault, PIN, TOTP: kept |
| Profile | Sign out | Merge | Lock and Quit in the profile menu; System signs the desk out of the engine, and locking or quitting does too | One settings panel behind the profile menu |
| Security | Account password | Keep | Security, read only (waiting on the host) | Vault, PIN, TOTP, workspace lock: Engine |
| Security | 6-digit PIN change | Keep | Security, read only (waiting on the host) | Vault, PIN, TOTP: Engine |
| Security | Authenticator (TOTP) enrolment | Keep | Security, read only (waiting on the host) | Vault, PIN, TOTP: Engine |
| Security | Delete account | Keep | Security, read only (waiting on the host) | Vault: Engine |
| Security | IP tracking, bans, auto-ban, unban | Cut | Not rebuilt | Server hosting cut: the IP allow-list and rate-limit admin routes |
| General | Developer features | Cut | Not rebuilt | 19-section Settings merged into one panel; nothing in the desk is hidden behind it |
| General | Inline hints, guided tours, AI companion, reset hints, replay tour | Cut | Not rebuilt | Web front end cut; the AI companion's place is the Studio |
| General | Font size (small, normal, large) | Merge | Appearance: text size (six steps) and the profile menu's Size list | The base look: the text size setting |
| Appearance | Theme | Merge | Appearance and the profile menu's Theme list (five themes) | The base look: five themes |
| Appearance | Background picker | Cut | Not rebuilt | The base look replaces the web design tokens |
| Appearance | Density (compact, comfortable) | Merge | Appearance: text size | The base look: the text size setting |
| Appearance | Reduce motion | Cut | Not rebuilt; the desk has no decorative motion | Web front end cut |
| Ticker | Mode, speed, symbols | Keep | Not built yet: the desk has no ticker strip. It comes with the strip | The base look: the top bar with its clock and ticker |
| Keyboard | Shortcut list | Merge | Shortcuts, from the one table that binds the keys | Every trading screen: hotkeys |
| Keyboard | Remap keys, conflicts, reset | Keep | Shortcuts: Change beside each one, a refusal when the keys are in use, and a button for the usual keys | Every trading screen: hotkeys |
| Brokers | Broker connect, accounts | Keep | Brokers, read from the engine: accounts, sign-in state, brokers and rate limits (see [Desk Brokers](desk-brokers.md)); connecting and signing in stay in the terminal for now | Broker adapters, rate limits, credential rotation: kept |
| Trading | Default exchange, product, order type, quantity | Cut | Not rebuilt | Order Pad, Order Ladder: cut, use the Scalper's order panel |
| Risk | Kill switch | Keep | The Safety widget (already built) | Safety chain, kill switch: kept |
| Risk | Most open positions, most margin in use, largest net delta and vega | Keep | Risk and safety, read only (waiting on the host) | Safety chain: Engine |
| Risk | MTM stop-loss, MTM target | Keep | Risk and safety, read only (waiting on the host) | Safety chain: Engine |
| Risk | Opening risk capital, daily-loss pause and hard stop, reset the day's stop | Keep | Risk and safety, read only (waiting on the host) | Safety chain: Engine |
| Risk | Sync limits to the engine | Merge | Not needed: the engine is the only owner | Safety chain: Engine |
| Risk | Position lot and order-rate references | Cut | Not rebuilt; the desk gate's own limits are shown instead | Position sizing: cut |
| Leverage | Broker margin tiles | Cut | Not rebuilt | Leverage routes: cut |
| Practice | Virtual capital, reset, export and import, exit price feed | Keep | Practice, read only (waiting on the host) | Practice sandbox: kept |
| AI and LLM | Providers, keys, sign-in, managed Ollama, models, skills | Merge | AI models: providers, keys and the AI of each job. Loading and training models stay in the Studio | AI Centre, LLM providers, managed Ollama: Merge, Studio |
| Telegram | Bot token, chat ID, test message | Cut | Not rebuilt; alerts come through the desk's notices | Telegram and webhooks: cut |
| Data paths | Fast and archive storage folders | Keep | Data: still in the terminal for now (see [Desk Data](desk-data.md)); the engine's stores and disk are read from the engine | History downloads and store: Engine, with a small Data panel in Settings |
| Data paths | Datasets and leases | Keep | Data, read from the engine: the recorded datasets and their coverage; leases stay in the terminal for now | History downloads and store: Engine |
| Data paths | Download watchlist, history downloads | Keep | Still in the terminal: Historify waits on an owner decision (see [Desk Data](desk-data.md)) | History downloads and store: Engine |
| Data paths | Tick capture and retention, Bhavcopy | Keep | Data, read from the engine: tick capture and the local price store; the Bhavcopy fetch is cut (see [Desk Data](desk-data.md)) | Tick retention: Engine |
| Monitoring | Broker, storage, disk, memory, processor health | Merge | System, read only, read from the engine | Latency and observability: a small System panel |
| Monitoring | Order latency by broker | Merge | System, read only, read from the engine | Latency and observability: a small System panel |
| Monitoring | Traffic stats | Cut | Not rebuilt | Traffic-log and monitoring routes: cut |
| Presets | Workspace presets | Cut | Not rebuilt; desk layouts stay in the Layouts menu | 71 widgets and 17 layout presets: cut |
| Updates | Shell and source updates | Keep | Updates: looks for a new version, installs it, and goes back to the one before | Electron: cut; the engine updates the native app |
| Support | Report a bug with diagnostics | Cut | Not rebuilt; Logs shows the desk's log file | Support routes: cut |
| About | Version, links, version inventory | Keep | About: version, licence, typefaces | One settings panel behind the profile menu |
| (page) | Restart services | Cut | Not rebuilt | Server hosting: cut |

Settings that are new in the desk and have no React match: **Window** (keep the
desk running in the tray when the window is closed, or ask to quit), the desk
order gate's limits (the lots in one order, the MTM breaker at a ₹25,000
day loss) shown read only under Risk and safety, below the engine's order
limits, which are changed there with the PIN when the engine's Rust order
routes are on, as is AI's permission to trade Live (one AI, one account, a last
day, with Stop), the desk's own files under
Data, and the graphics adapter under System.

## Counts

Rows in the table: 44. **Keep:** 19 (4 built or already in the desk, 2 not
built yet, 3 read from the engine with their writes still in the terminal
(broker accounts, datasets, tick capture), and 10 waiting on the host).
**Merge:** 12 (11 built or no longer needed, 1 going to the Studio). **Cut:**
13, none rebuilt.

## Waiting on the host

These show in the native panel with **Set in the engine for now** and no
control until the Rust host serves them:

- Security: account password, 6-digit PIN, authenticator (TOTP), delete account.
- Risk and safety, while the engine is on its older order routes (with the Rust
  ones on, its limits are read and changed here): daily-loss pause and hard stop, MTM stop-loss and target,
  opening risk capital, most open positions, most margin in use, largest net
  delta and vega.
- Practice: Practice capital, reset, export and import, server price feed.
- Brokers: connecting and signing in to broker accounts, changing rate limits and
  credential rotation. The accounts, their sign-in state, the brokers and the
  rate limits are no longer waiting: they are read from the engine once the desk
  is signed in (see [Desk Brokers](desk-brokers.md)).
- Data: storage folders, dataset leases, the download list and history
  downloads. Tick capture, the local price store, the recorded datasets and the
  engine's stores and disk are no longer waiting: they are read from the engine
  once the desk is signed in (see [Desk Data](desk-data.md)), and show as "Set
  in the engine for now" until then.
- System's engine health and order latency are no longer waiting: they are read
  from the engine once the desk is signed in, and show as "Set in the engine
  for now" until then.
