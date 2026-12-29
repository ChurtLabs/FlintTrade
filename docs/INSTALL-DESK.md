# Install, update and roll back the desk

The native desk (`apps/desk`) ships as five **unsigned** installers, one
release at a time, with a `SHA256SUMS.txt` over all five:

| System | File |
|---|---|
| Windows 10 or 11, x64 | `FlintTrade-Desk-<version>-win-x64-setup.exe` (NSIS) |
| Linux x64, Ubuntu 26.04 or later (or a Debian as new) | `FlintTrade-Desk-<version>-linux-x64.deb` |
| Linux x64, any distribution as new as Ubuntu 26.04 | `FlintTrade-Desk-<version>-linux-x64.AppImage` |
| macOS 13 or later, Apple Silicon | `FlintTrade-Desk-<version>-mac-arm64.dmg` |
| macOS 13 or later, Intel | `FlintTrade-Desk-<version>-mac-x64.dmg` |

`<version>` is the release version from the repository's `VERSION` file,
for example `0.1.0`. The Linux files are built on Ubuntu 26.04, so they need
its C library or newer, the same floor as FlintTrade's other Linux packages.

The installers hold the desk only. The desk reads the FlintTrade engine on
this computer (`127.0.0.1:5100`), so the engine is installed and started the
usual way ([Desktop app](DESKTOP.md) or the [User Guide](USER_GUIDE.md))
until the two become one program.

## Where the files come from

The **Desk Installers** workflow (`.github/workflows/desk-installers.yml`)
builds them for a release tag, or when it is run by hand from the Actions
tab. When Release Please makes a release, it starts the workflow on the new
`v<version>` tag; a release published by hand starts it too. A run on a tag
checks that the tag equals `v` + `VERSION` and points at the commit being
built. It never runs on pull requests, merge queues or pushes. Each run
uploads one artifact, `flinttrade-desk-installers-<version>`, that holds the
five installers and `SHA256SUMS.txt`.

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
| Desk log | `~/.local/state/FlintTrade/logs` | `~/Library/Logs/FlintTrade` | `%LOCALAPPDATA%\FlintTrade\logs` |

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

## Update in place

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

## Roll back

Rolling back is installing the previous version again; your workspace is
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

The workspace, layouts and log stay until you delete those folders yourself.

## Build the installers yourself

The packaging tool is [cargo-packager](https://github.com/crabnebula-dev/cargo-packager),
pinned to 0.11.8. Its settings are in `apps/desk/packaging/installers.toml`;
`scripts/build-desk-installers.py` adds the version from `VERSION`, builds
the desk with `--locked`, packages each format and writes
`SHA256SUMS.txt`:

```sh
cargo install cargo-packager --version 0.11.8 --locked
# Linux (needs the libraries listed in .github/workflows/desk.yml)
APPIMAGE_EXTRACT_AND_RUN=1 python3 scripts/build-desk-installers.py --formats deb,appimage
# macOS, one call per kind of Mac
python3 scripts/build-desk-installers.py --target aarch64-apple-darwin --formats dmg
python3 scripts/build-desk-installers.py --target x86_64-apple-darwin --formats dmg
# Windows
python scripts/build-desk-installers.py --formats nsis
```

The files land in `dist-desk/`. Each system builds only its own formats.
cargo-packager fetches its own helpers the first time (linuxdeploy for the
AppImage, NSIS on Windows, create-dmg on macOS).
