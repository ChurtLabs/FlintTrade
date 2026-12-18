#!/usr/bin/env bash
# Builds the Dioxus screen into ui/dist for the Tauri shell: cargo for
# WebAssembly, then wasm-bindgen 0.2.130 (the version in Cargo.lock) and,
# when it is on PATH, wasm-opt -Oz.
set -euo pipefail
cd "$(dirname "$0")"
cargo build -p trial-phone-ui --target wasm32-unknown-unknown --release
rm -rf ui/dist && mkdir -p ui/dist
wasm-bindgen --target web --no-typescript --out-dir ui/dist \
  target/wasm32-unknown-unknown/release/trial-phone-ui.wasm
if command -v wasm-opt >/dev/null; then
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
    -o ui/dist/trial-phone-ui_bg.wasm ui/dist/trial-phone-ui_bg.wasm
fi
cp ui/index.html ui/dist/
ls -l ui/dist
