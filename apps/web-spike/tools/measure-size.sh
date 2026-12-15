#!/usr/bin/env bash
# Builds both apps in release for wasm32, runs the same wasm-bindgen and
# wasm-opt -Oz on each, and prints raw, gzip and brotli sizes. Tool-neutral:
# it does not use dx or Trunk, so the two apps are measured the same way.
#
# Needs on PATH: wasm-bindgen 0.2.130, wasm-opt (Binaryen), node.
set -euo pipefail
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"
out="${OUT_DIR:-$target/spike-size}"
for app in dioxus leptos; do
  # One app at a time, so Cargo does not merge the two apps' features.
  cargo build --release --target wasm32-unknown-unknown -p "web-spike-$app"
  rm -rf "$out/$app" && mkdir -p "$out/$app"
  wasm-bindgen --target web --no-typescript --out-dir "$out/$app" \
    "$target/wasm32-unknown-unknown/release/web-spike-$app.wasm"
  wasm-opt -Oz --enable-bulk-memory --enable-nontrapping-float-to-int \
    --enable-sign-ext --enable-mutable-globals --enable-reference-types \
    --enable-multivalue \
    -o "$out/$app/opt.wasm" "$out/$app/web-spike-${app}_bg.wasm"
  node tools/sizes.mjs "$target/wasm32-unknown-unknown/release/web-spike-$app.wasm" \
    "$out/$app/web-spike-${app}_bg.wasm" "$out/$app/opt.wasm" "$out/$app/web-spike-$app.js"
done
