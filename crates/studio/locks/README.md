# FlintTrade's hashed lock for the managed Studio

Unsloth's installer pins much of Studio's Python stack only by a minimum
version and publishes no hashes, so the same Unsloth commit can install other
bytes from one day to the next. These files are FlintTrade's own lock for it:
every PyPI package the **chat-only** profile ends up with, at one exact
version, with the SHA-256 of every file PyPI serves for that version.

| File | Platform | Python |
| --- | --- | --- |
| `x86_64-manylinux_2_28.txt` | Linux on x86-64, glibc 2.28 or newer | 3.13 |
| `aarch64-apple-darwin.txt` | macOS on Apple Silicon | 3.13 |
| `x86_64-pc-windows-msvc.txt` | Windows on x86-64 (Intel or AMD) | 3.13 |

`inputs/` holds what they are compiled from: `withdeps.in` and `nodeps.in`,
gathered from the requirement files the pinned installer applies with and
without dependencies for `--no-torch`, and copies of the installer's own
`constraints.txt` and `overrides-darwin-arm64.txt` (which it exports as
`UV_OVERRIDE` on Apple Silicon). Windows on x86-64 uses the same inputs: the
pinned `install.ps1` hands the same requirement files to the same
`install_python_stack.py` and exports no `UV_OVERRIDE` of its own there, so
the lock differs from Linux's only where packages carry markers of their own
(for example `pywin32`, `win32-setctime` and an older `accelerate`).

## How the install uses them

`flinttrade_studio::install` (see `src/lock.rs` for the check):

1. Unsloth's installer runs unchanged, with `UV_EXCLUDE_NEWER` set to the
   lock's date, so it resolves to the lock's versions: `install.sh` on Linux
   and macOS, `install.ps1` through Windows PowerShell on Windows.
2. On Windows only, FlintTrade installs unsloth-zoo at the pinned commit
   itself. The pinned `install.ps1` does not read `UNSLOTH_ZOO_REF` and always
   asks for unsloth-zoo's main branch, so the installer also runs with
   `UV_OVERRIDE` naming a file (written beside Studio's home) that holds
   `unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@<pinned commit>`,
   which uv puts in place of every unsloth-zoo requirement, and FlintTrade
   then runs `uv pip install --no-deps --reinstall-package unsloth-zoo` with
   that same requirement in case the installer took another path.
3. Studio's Python is checked to be the lock's (3.13). The Windows installer
   takes any Python 3.11 to 3.13 it finds on the computer before it asks uv
   for one, and a lock for 3.13 does not fit another.
4. FlintTrade reinstalls every locked package with
   `uv pip install --python <Studio's python> --require-hashes --no-deps --reinstall -r <lock>`,
   with a uv cache of its own in `studio/home/flinttrade/uv-cache`, so every
   PyPI package is the locked bytes.
5. `uv pip freeze` is compared with the lock. A package missing, extra or at
   another version stops the install. Outside the lock it accepts only what
   the installer takes from source: Unsloth editable from the checkout,
   unsloth-zoo and Diffusers main at their pinned commits, the two
   data-designer plugins from the checkout, triton-kernels from triton's git
   on Linux, and pip from Python's own `ensurepip`.

The training profile, Linux on Arm and Intel Macs have no lock yet. There the
plan is the installer alone, as before (on Windows, with step 2 still), and
the desk shows "Not hash-checked". Windows on Arm is refused: its installer
resolves PyTorch through overrides and wheels of its own that FlintTrade has
not pinned.

## Moving the pin

The lock date, the uv version and the Unsloth commit live in
`crates/studio/src/pin.rs`; the script reads them from there and the tests
check every lock's header against them.

1. Move `UNSLOTH_COMMIT`, `UNSLOTH_VERSION`, `UNSLOTH_ZOO_COMMIT` and
   `DIFFUSERS_MAIN_COMMIT` as the module says, and set
   `STUDIO_LOCK_EXCLUDE_NEWER` to the new cutoff (a UTC midnight after the
   release). Set `STUDIO_LOCK_UV_VERSION` to the installer's
   `UV_PINNED_VERSION` (in its `install.sh`).
2. Check `scripts/compile_studio_lock.py` against the new
   `studio/install_python_stack.py`: which files are applied with and without
   dependencies for `--no-torch`, and `NO_TORCH_SKIP_PACKAGES`. Check the new
   `install.ps1` too: whether it now reads `UNSLOTH_ZOO_REF` (then the Windows
   zoo steps can go), still passes a caller's `UV_OVERRIDE` on, and exports no
   `UV_OVERRIDE` of its own on x86-64.
3. Install the pinned uv into a scratch virtual environment
   (`python3 -m venv /tmp/uv && /tmp/uv/bin/pip install uv==<version>`) and run,
   from the repository root:

   ```sh
   python3 scripts/compile_studio_lock.py --uv /tmp/uv/bin/uv --assemble /path/to/unsloth
   ```

   `--assemble` gathers `inputs/` again from a checkout of the new commit (it
   refuses any other commit); without it the committed inputs are compiled.
   The script refuses any uv but the pinned one. `--target` compiles one lock
   only (for example `--target x86_64-pc-windows-msvc`).
4. Run `cargo test -p flinttrade-studio` and review the lock's diff like any
   dependency change.

## What the lock does not cover

- **The installer's pip fallback.** When a uv step fails, the installer can
  retry with pip, which ignores `UV_EXCLUDE_NEWER`. The hashed reinstall
  replaces whatever that installed, and the freeze check catches anything
  left over.
- **Build dependencies.** A few packages publish only source
  (`antlr4-python3-runtime`, `argbind`, `randomname`). Their own archives are
  hash-checked, but the build tools uv fetches to build them are not.
- **Transformers sidecars.** Studio's `setup.sh` puts extra copies of
  transformers (and tiktoken) into folders of their own with `--target`.
  `uv pip freeze` does not see them, so the check does not either.
- **Source installs.** unsloth-zoo and Diffusers main are pinned by commit
  only (git checks the commit; the Diffusers archive route checks the
  archive's SHA-256), and triton-kernels by the installer's branch, not by
  FlintTrade.
- **uv itself.** The lock steps run the uv the installer used: the one it
  downloads (checked against its SHA-256) into `UV_INSTALL_DIR`,
  `UV_UNMANAGED_INSTALL`, `XDG_BIN_HOME`, `$XDG_DATA_HOME/../bin` or
  `~/.local/bin` (`%USERPROFILE%\.local\bin` on Windows), else, on Windows,
  one winget installed (`%LOCALAPPDATA%\Microsoft\WinGet\Links`), else a new
  enough `uv` already on `PATH`. Studio's own environment has no uv.
- **Windows: what the installer brings along.** `install.ps1` may take a
  Python 3.11 to 3.13 already on the computer (the Python check stops the
  install unless it is 3.13), may install or upgrade uv with winget, and its
  `setup.ps1` may install Git, CMake, Visual Studio Build Tools or CUDA with
  winget for llama.cpp. None of those are FlintTrade's lock; winget checks
  their publishers' hashes.
- **Windows: a folder with a space.** uv splits `UV_OVERRIDE` at spaces, so
  when the path of FlintTrade's folder has one, the installer runs without
  the override and resolves unsloth-zoo's main on its own; FlintTrade's own
  unsloth-zoo step and the freeze check still put and hold the pinned commit
  in place, but whatever main asked for during the installer's own run is
  installed first (the hashed reinstall and the freeze check then catch any
  package that is not the lock's).
- **Windows training.** The training profile on Windows has no lock: it gets
  the pinned unsloth-zoo and the installer's own choices otherwise.
