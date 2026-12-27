#!/bin/bash
# Reads the pinned pnpm version. Sourced by setup.sh and the installers in
# scripts/install/. No side effects: functions only.

flinttrade_pinned_pnpm_version() {
  # One home for the pin: root package.json packageManager. Do not write the
  # version down a second time.
  local repo="${1:-}"
  if [ ! -f "${repo}/package.json" ]; then
    echo "ERROR: ${repo}/package.json is missing; cannot resolve the pinned pnpm." >&2
    return 1
  fi
  if command -v node >/dev/null 2>&1; then
    (cd "$repo" && node -p "const v=(require('./package.json').packageManager||'').split('+')[0];if(!v.startsWith('pnpm@'))throw new Error('root package.json must pin pnpm in its packageManager field');v.slice(5)")
    return
  fi
  if command -v python3 >/dev/null 2>&1; then
    python3 -c 'import json, sys
pin = json.load(open(sys.argv[1], encoding="utf-8")).get("packageManager", "").split("+")[0]
if not pin.startswith("pnpm@"):
    raise SystemExit("root package.json must pin pnpm in its packageManager field")
print(pin[len("pnpm@"):])' "${repo}/package.json"
    return
  fi
  # Web installers run before Node or Python exist, so read the field as text.
  local pin
  pin="$(sed -n 's/.*"packageManager"[[:space:]]*:[[:space:]]*"pnpm@\([0-9][^+"]*\).*/\1/p' "${repo}/package.json" | head -n 1)"
  if [ -z "$pin" ]; then
    echo "ERROR: ${repo}/package.json must pin pnpm in its packageManager field." >&2
    return 1
  fi
  printf '%s\n' "$pin"
}
