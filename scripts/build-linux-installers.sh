#!/usr/bin/env bash
# Build the desk's Linux installers on Ubuntu 22.04, in a container, so that
# they run on any distribution from 2022 on: a program needs the C library it
# was built with, or a newer one. The AppImage's libraries come from the
# container too. Needs Docker and rustup; see docs/INSTALL-DESK.md.
#
#   scripts/build-linux-installers.sh [output folder, default dist-desk]
set -euo pipefail

# ubuntu:22.04, by digest.
IMAGE="ubuntu@sha256:f8094bc50f643efc04935a4bc01e4050c7e117cfaefc6653c8215aa876f7762f"
CARGO_PACKAGER_VERSION="${CARGO_PACKAGER_VERSION:-0.11.8}"
TARGET="x86_64-unknown-linux-gnu"

if [[ "${1:-}" != "--inside" ]]; then
  root="$(cd "$(dirname "$0")/.." && pwd)"
  out="$(realpath -m "${1:-$root/dist-desk}")"
  mkdir -p "$out"
  (cd "$root/apps/desk" && { rustup show active-toolchain || rustup toolchain install; })
  # The computer's Rust, and a build folder of its own: objects made for a
  # newer system must not be mixed in.
  exec docker run --rm \
    --volume "$root:/src" --volume "$out:/out" \
    --volume "${RUSTUP_HOME:-$HOME/.rustup}:/root/.rustup" \
    --volume "${CARGO_HOME:-$HOME/.cargo}:/root/.cargo" \
    --env CARGO_PACKAGER_VERSION --env OWNER="$(id -u):$(id -g)" \
    "$IMAGE" /src/scripts/build-linux-installers.sh --inside
fi

export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -y -q --no-install-recommends \
  build-essential ca-certificates desktop-file-utils file git pkg-config python3 python3-tomli \
  libfontconfig-dev libfreetype-dev libssl-dev libvulkan-dev libwayland-dev \
  libx11-xcb-dev libxcb-xkb-dev libxkbcommon-dev libxkbcommon-x11-dev libzstd-dev

export CARGO_TARGET_DIR=/src/target/ubuntu-22.04
# Not the computer's own programs, which may need its newer C library.
export PATH="/opt/tools/bin:/root/.cargo/bin:$PATH"
# linuxdeploy runs without FUSE in a container.
export APPIMAGE_EXTRACT_AND_RUN=1
trap 'chown -R "${OWNER:-0:0}" /out /src/target /root/.cargo /root/.rustup' EXIT
cd /src
cargo install cargo-packager --version "$CARGO_PACKAGER_VERSION" --locked --root /opt/tools
python3 scripts/build-desk-installers.py --target "$TARGET" --formats deb,appimage --out /out
