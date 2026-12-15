#!/usr/bin/env bash
# Builds both apps in release, binds each with wasm-bindgen --target web,
# bundles the glue into one classic script with esbuild (jsdom runs classic
# scripts in the page, not modules) and runs tools/check.mjs on it.
# Needs on PATH: wasm-bindgen 0.2.130, esbuild, node with jsdom installed
# where tools/check.mjs can import it (set CHECK_DIR to that folder).
set -euo pipefail
cd "$(dirname "$0")/.."
target="${CARGO_TARGET_DIR:-target}"
out="$target/spike-check"
check_dir="${CHECK_DIR:-tools}"
cp tools/check.mjs "$check_dir/check.mjs" 2>/dev/null || true
status=0
for app in dioxus leptos; do
  cargo build --release --target wasm32-unknown-unknown -p "web-spike-$app"
  rm -rf "${out:?}/$app" && mkdir -p "$out/$app"
  wasm-bindgen --target web --no-typescript --out-dir "$out/$app" \
    "$target/wasm32-unknown-unknown/release/web-spike-$app.wasm"
  esbuild "$out/$app/web-spike-$app.js" --bundle --format=iife \
    --global-name=wasm_bindgen --log-level=error --outfile="$out/$app/classic.js"
  echo "== $app"
  node "$check_dir/check.mjs" "$out/$app/classic.js" "$out/$app/web-spike-${app}_bg.wasm" || status=1
done
exit $status
