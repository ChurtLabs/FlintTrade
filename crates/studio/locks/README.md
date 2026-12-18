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

`inputs/` holds what they are compiled from: `withdeps.in` and `nodeps.in`,
gathered from the requirement files the pinned installer applies with and
without dependencies for `--no-torch`, and copies of the installer's own
`constraints.txt` and `overrides-darwin-arm64.txt` (which it exports as
`UV_OVERRIDE` on Apple Silicon).

## How the install uses them

`flinttrade_studio::install` (see `src/lock.rs` for the check):

1. Unsloth's installer runs unchanged, with `UV_EXCLUDE_NEWER` set to the
   lock's date, so it resolves to the lock's versions.
2. FlintTrade reinstalls every locked package with
   `uv pip install --python <Studio's python> --require-hashes --no-deps --reinstall -r <lock>`,
   with a uv cache of its own in `studio/home/flinttrade/uv-cache`, so every
   PyPI package is the locked bytes.
3. `uv pip freeze` is compared with the lock. A package missing, extra or at
   another version stops the install. Outside the lock it accepts only what
   the installer takes from source: Unsloth editable from the checkout,
   unsloth-zoo and Diffusers main at their pinned commits, the two
   data-designer plugins from the checkout, triton-kernels from triton's git
   on Linux, and pip from Python's own `ensurepip`.

The training profile, Linux on Arm, Intel Macs and Windows have no lock yet.
There the plan is the installer alone, as before, and the desk shows
"Not hash-checked".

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
   dependencies for `--no-torch`, and `NO_TORCH_SKIP_PACKAGES`.
3. Install the pinned uv into a scratch virtual environment
   (`python3 -m venv /tmp/uv && /tmp/uv/bin/pip install uv==<version>`) and run,
   from the repository root:

   ```sh
   python3 scripts/compile_studio_lock.py --uv /tmp/uv/bin/uv --assemble /path/to/unsloth
   ```

   `--assemble` gathers `inputs/` again from a checkout of the new commit (it
   refuses any other commit); without it the committed inputs are compiled.
   The script refuses any uv but the pinned one.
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
- **uv itself.** The two lock steps run the uv the installer used: the one it
  downloads (checked against its SHA-256) into `UV_INSTALL_DIR`,
  `UV_UNMANAGED_INSTALL`, `XDG_BIN_HOME`, `$XDG_DATA_HOME/../bin` or
  `~/.local/bin`, else a new enough `uv` already on `PATH`. Studio's own
  environment has no uv.
