# Backup and restore

FlintTrade keeps one encrypted backup file of your workspace: your journal,
layouts, strategies, Practice account, settings, orders and logs of what the
AI did. FlintTrade makes one each day once you have chosen a passphrase, and
you can make one whenever you like. The same file moves FlintTrade to a new
computer.

**Settings > Backup** does all of this: it sets the passphrase,
makes a backup, checks one and restores one. A restore asked for there is opened
and checked at once, and goes in the next time FlintTrade starts.

The `flinttrade-store` command below does the same from a checkout of this
repository, for when the app does not open.

## Choose a passphrase

```bash
cargo run --release -p flinttrade-store -- backup setup
```

It asks for a passphrase of at least 12 characters. **Keep it safe.** Nobody
can open a backup without it, and a lost passphrase cannot be recovered.
FlintTrade keeps no copy; what it keeps can only write backups, not read them.

| Option | What it does |
|---|---|
| `--folder <path>` | Keep backups somewhere else, such as another drive or a folder your cloud drive copies. Without it they go in `backups/` in the workspace, which does not help if the disk fails. |
| `--keep <number>` | How many daily backups to keep: 14 unless you say otherwise. Backups you ask for yourself are never deleted. |
| `--prices` | Put downloaded prices and contract lists in too. These make backups much larger, and can be downloaded again. |

Run it again to change any of these. Backups made before then still open with
the passphrase they were made with.

## When backups are made

FlintTrade makes the day's backup as it starts, or during the day if it stays
open. If the backup folder is on a drive that is not plugged in, FlintTrade
starts all the same and tries again every 15 minutes. To make one yourself,
with FlintTrade open or closed:

```bash
cargo run --release -p flinttrade-store -- backup now
cargo run --release -p flinttrade-store -- backup list
```

Now and then, check that a backup opens. This reads every file in it and
changes nothing:

```bash
cargo run --release -p flinttrade-store -- backup check <file>
```

## Restore, or move to a new computer

Quit FlintTrade first, then:

```bash
cargo run --release -p flinttrade-store -- backup restore <file>
```

The whole backup is checked before anything changes. The files it replaces are
moved into `snapshots/.replaced-<time>/` in the workspace, never deleted, and a
restore that stops part way is undone the next time FlintTrade starts.

- **On the same computer,** your broker accounts, password and PIN stay as they
  are. So do this computer's own safety records: the stop button, the day's
  loss, the orders sent, the protection rules and the audit log. A backup could
  hold an older one that has forgotten a stop or a loss. If one of them is
  missing or damaged, it comes from the backup.
- **On a new computer,** set your password and connect your broker and services
  again. Keys are never in a backup.

## What is left out

- **Keys:** broker credentials, your password, PIN and authenticator, service
  keys and paired devices.
- **Prices and contract lists,** unless you use `--prices`.
- **Logs, snapshots and other backups.**
- **Price folders you moved out of the workspace** (`storage.archive` and
  `storage.fast` in `workspace.json`).

Files FlintTrade was writing the whole time a backup was made, and links to
places outside the workspace, are left out and named when the backup is made.

The file is a short FlintTrade header, then an [age](https://age-encryption.org)
key locked with your passphrase, then the files themselves encrypted to that
key with post-quantum encryption.

## The workspace folder

The command finds the workspace itself:

| Platform | Workspace directory |
|---|---|
| Linux | `~/.flinttrade/` |
| macOS | `~/Library/Application Support/flinttrade/` |
| Windows | `%APPDATA%\flinttrade\` |
| Override | `FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME` (in that precedence order) |
