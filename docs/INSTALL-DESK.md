# Install, update and roll back the desk

The native desk (`apps/desk`) ships as five **unsigned** installers, one
release at a time, with a `SHA256SUMS.txt` over all of them:

| System | File |
|---|---|
| Windows 10 or 11, x64 | `FlintTrade-Desk-<version>-win-x64-setup.exe` (NSIS) |
| Linux x64, Ubuntu 22.04 or later, Debian 12 or later | `FlintTrade-Desk-<version>-linux-x64.deb` |
| Linux x64, most distributions from 2022 on | `FlintTrade-Desk-<version>-linux-x64.AppImage` |
| macOS 13 or later, Apple Silicon | `FlintTrade-Desk-<version>-mac-arm64.dmg` |
| macOS 13 or later, Intel | `FlintTrade-Desk-<version>-mac-x64.dmg` |

`<version>` is the release version from the repository's `VERSION` file,
for example `0.1.0`. The Linux files are built on Ubuntu 22.04, so they need
its C library (glibc 2.35) or a newer one.

Each installer holds the desk, FlintTrade's engine (`flinttrade-host`) and the
program the engine tests Python strategies in (`flinttrade-script`), and needs
no Python. The desk starts the engine when it opens, on
`127.0.0.1:5100`, and the engine stops when the desk does. If another
FlintTrade already runs there, the desk uses that one.

**Not everything is in it yet.** FlintTrade is moving from Python to Rust. The
installed engine answers only the parts that have moved, such as your account
and sign-in; the desk shows the rest as not open. For brokers, prices and
orders today, start FlintTrade the usual way
([Desktop app](DESKTOP.md) or the [User Guide](USER_GUIDE.md)) before you open
the desk.

## Where the files come from

The **Desk Installers** workflow (`.github/workflows/desk-installers.yml`)
builds them for a release tag, or when it is run by hand from the Actions
tab. When Release Please makes a release, it starts the workflow on the new
`v<version>` tag; a release published by hand starts it too. A run on a tag
checks that the tag equals `v` + `VERSION` and points at the commit being
built. It never runs on pull requests, merge queues or pushes. Before it
uploads an installer, it installs it on the system it is for and checks that
its engine starts, answers and ends (`scripts/try-desk-installer.py`). Each run
uploads one artifact, `flinttrade-desk-installers-<version>`, that holds the
five installers, `SHA256SUMS.txt`, and
`FlintTrade-Desk-<version>-packages.cdx.json`: every outside Rust package in
them with its version, licence and checksum, in the CycloneDX format
(`scripts/generate-sbom.py`).

## Unsigned: what to expect

Nothing is signed or notarised: no certificate was bought. Each system warns
once before the first start. The checksum below is how you know the file is
the one the workflow built.

- **Windows:** SmartScreen says "Windows protected your PC". Choose
  **More info**, then **Run anyway**.
- **macOS:** the first open says Apple cannot check the app. Open
  **System Settings > Privacy & Security**, find the line about
  FlintTrade Desk and choose **Open Anyway**, then confirm. If macOS instead
  says the app "is damaged", it is the download quarantine on an unsigned
  app, not a broken file; after checking the checksum, run
  `xattr -dr com.apple.quarantine "/Applications/FlintTrade Desk.app"` once.
- **Linux:** no warning. An AppImage needs the execute bit
  (`chmod +x`).

## Check the download

Keep `SHA256SUMS.txt` in the same folder as the installer(s), then:

```sh
# Linux
sha256sum --check --ignore-missing SHA256SUMS.txt
# macOS
shasum -a 256 --check --ignore-missing SHA256SUMS.txt
```

```powershell
# Windows (PowerShell): compare with the installer's line in SHA256SUMS.txt
Get-FileHash .\FlintTrade-Desk-<version>-win-x64-setup.exe -Algorithm SHA256
```

Every line must say `OK` (or the PowerShell hash must equal the line, case
aside). With a checkout of this repository, the same check over a whole
folder of artefacts, which also fails on any file the sums do not list, is:

```sh
python3 scripts/check-sha256sums.py <folder>
```

## Your workspace is outside the install

Installing, updating, rolling back and uninstalling replace only the
program. Your data stays where it is:

| What | Linux | macOS | Windows |
|---|---|---|---|
| Workspace (PIN, stores) | `~/.flinttrade` | `~/Library/Application Support/flinttrade` | `%APPDATA%\flinttrade` |
| Layouts and look | `~/.config/FlintTrade` | `~/Library/Application Support/FlintTrade` | `%APPDATA%\FlintTrade` |
| Desk and engine logs | `~/.local/state/FlintTrade/logs` | `~/Library/Logs/FlintTrade` | `%LOCALAPPDATA%\FlintTrade\logs` |

`FLINTTRADE_WORKSPACE_DIR`, then `FLINTTRADE_HOME`, move the workspace
elsewhere, as for the rest of FlintTrade.

## Install

Quit the desk first if it is running (its tray icon > **Quit**).

- **Windows:** run the setup `.exe`. It installs for you alone under
  `%LOCALAPPDATA%\FlintTrade Desk`, with no administrator prompt, and adds a
  Start menu entry.
- **Debian or Ubuntu:** `sudo apt install ./FlintTrade-Desk-<version>-linux-x64.deb`.
  The desk is then `flinttrade-desk` on the command line and in the
  applications menu.
- **Other Linux:** `chmod +x FlintTrade-Desk-<version>-linux-x64.AppImage`
  and run it. Keep it anywhere you like, for example `~/Applications`.
- **macOS:** open the `.dmg` that matches your Mac (Apple menu > About This
  Mac: "Apple M…" is Apple Silicon, "Intel" is Intel) and drag
  **FlintTrade Desk** to **Applications**.

## Update

FlintTrade can fetch and install a new version itself, from **Settings**,
**Updates** (`GET /v1/updates` and the routes under it). It works like this:

1. Once a day it looks on GitHub for a later release. You can turn that off.
   GitHub sees your internet address, as for any download, and nothing about
   you or your trades.
   At the same time it looks for newer order rules and charges. Those need no
   installer: once proved, they are used from the next start.
   Every half hour it also reads a small file of warnings about versions that
   are not safe to trade with. The desk says one that is about your version,
   and **Updates** shows it for as long as it holds.
   Such a warning can also put new Live orders at one broker on hold, until a
   later file lifts it. You can still close positions and cancel orders. If
   you turned looking off, **Look for a new version** reads the file too.
2. When you ask, it downloads the installer, and this version's own as the way
   back. It keeps an installer only if GitHub's signed proof says that this
   repository's Desk Installers workflow built it from that version's tag.
3. It never installs by itself. If you ask while a market is open, or when it
   cannot see your open positions, it says so and asks again.
4. The desk closes. A helper copies your workspace (not the prices you can
   download again), makes your [encrypted backup](setup/backup.md) if you set
   one up, installs, and opens the new version. On Debian and Ubuntu your
   system asks for your password. Without it nothing changes, and the version
   you had opens again.
5. If the new version does not start within three minutes, the helper puts
   back the old one and your workspace as it was, and opens it.

A FlintTrade built from source does not update itself.

### By hand

Install the newer version over the older one, exactly as above. The program
is replaced and the workspace, layouts and log are kept.

- **Windows:** run the newer setup `.exe`; it replaces the older install.
- **Debian or Ubuntu:** `sudo apt install ./FlintTrade-Desk-<newer>-linux-x64.deb`.
- **AppImage:** replace the old file with the new one (or keep both and run
  the new one).
- **macOS:** drag the newer app to **Applications** and choose **Replace**.

Before an update, [make a backup](setup/backup.md), or copy the workspace
folder (table above). That is how you go back exactly if the newer version
changes how it stores something.

## Go back a version

After an update FlintTrade keeps the version before, so you can go back one
version. If the older version cannot read the newer files, your workspace goes
back to how it was at the update too. Your keys, the stop button, the day's
loss and the orders sent stay as they are now, and everything that was replaced
is kept in `snapshots/.replaced-<time>` in your workspace.

### By hand

Going back by hand is installing the previous version again; your workspace is
kept, as for an update. Keep the previous release's installer and its
`SHA256SUMS.txt`, and check it first.

- **Windows:** run the previous version's setup `.exe`. The installer allows
  going to an older version.
- **Debian or Ubuntu:**
  `sudo apt install --allow-downgrades ./FlintTrade-Desk-<previous>-linux-x64.deb`.
- **AppImage:** run the previous version's file.
- **macOS:** drag the previous version's app to **Applications** and choose
  **Replace**.

If the newer version had already changed how it stores something, quit the
desk and restore the backup, or put back the copy, you made before updating.

## Uninstall

- **Windows:** Settings > Apps > Installed apps > FlintTrade Desk >
  Uninstall. The uninstaller removes the program only.
- **Debian or Ubuntu:** `sudo apt remove flinttrade-desk`.
- **AppImage:** delete the file.
- **macOS:** move **FlintTrade Desk** from Applications to the Bin.

The workspace, layouts and log stay. To remove them too, use **Settings**,
**Delete everything** before you uninstall: it lists the folders, takes your
PIN, then closes FlintTrade and deletes them. Positions and orders at your
brokers stay open. Folders you chose for backups or prices are named there and
stay. The password of your saved broker keys goes from the system keychain too.
Or delete the folders yourself, and the entry named **FlintTrade vault** in
your keychain.

## Build the installers yourself

The packaging tool is [cargo-packager](https://github.com/crabnebula-dev/cargo-packager),
pinned to 0.11.8. Its settings are in `apps/desk/packaging/installers.toml`;
`scripts/build-desk-installers.py` adds the version from `VERSION`, builds
the desk and the engine with `--locked`, packages each format and writes
`SHA256SUMS.txt`:

```sh
# Linux: in an Ubuntu 22.04 container, so it needs Docker and nothing else
scripts/build-linux-installers.sh
# macOS and Windows
cargo install cargo-packager --version 0.11.8 --locked
# macOS, one call per kind of Mac
python3 scripts/build-desk-installers.py --target aarch64-apple-darwin --formats dmg
python3 scripts/build-desk-installers.py --target x86_64-apple-darwin --formats dmg
# Windows
python scripts/build-desk-installers.py --formats nsis
```

The files land in `dist-desk/`. Each system builds only its own formats.
cargo-packager fetches its own helpers the first time (linuxdeploy for the
AppImage, NSIS on Windows, create-dmg on macOS).

`scripts/try-desk-update.py` takes two versions' installers through a backup
and a restore, an update, one that is undone, and going back.
`nightly-cross-platform.yml` runs it every week on Windows, macOS and Linux.
