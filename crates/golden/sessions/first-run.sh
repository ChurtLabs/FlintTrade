#!/usr/bin/env bash
# A first-run Practice session against a fresh workspace: create the
# operator, then the reads the desk makes when it opens. Point BASE at the
# recorder to make a cassette:
#
#   flinttrade-golden record --out crates/golden/cassettes/first-run.jsonl &
#   FLINT_GOLDEN_PASSWORD=... BASE=http://127.0.0.1:5199 crates/golden/sessions/first-run.sh
#
# Replay needs the same password, as FLINT_GOLDEN_SECRET_PASSWORD, against
# another fresh workspace (setup refuses a second operator).
set -euo pipefail

BASE="${BASE:-http://127.0.0.1:5199}"
PASSWORD="${FLINT_GOLDEN_PASSWORD:?set FLINT_GOLDEN_PASSWORD}"

curl -fsS "$BASE/v1/auth/status" >/dev/null

setup=$(curl -fsS -X POST "$BASE/v1/auth/setup" \
  -H 'content-type: application/json' \
  --data-binary @- <<JSON
{"username": "golden", "email": "golden@example.invalid", "password": "$PASSWORD", "pin": ""}
JSON
)
token=$(printf '%s' "$setup" | python3 -c 'import json, sys; print(json.load(sys.stdin)["data"]["token"])')

for path in \
  /v1/auth/status \
  /api/v1/health \
  /v1/shortcuts \
  /api/v1/accounts/status \
  /v1/accounts \
  /api/v1/instrument-lots \
  /api/v1/market/timings \
  /v1/sandbox/funds \
  /v1/sandbox/positions \
  /v1/sandbox/orders \
  /api/v1/orders/triggers \
  /api/v1/execution-sessions \
  /api/v1/security/settings; do
  curl -sS -o /dev/null -w "%{http_code} $path\n" -H "authorization: Bearer $token" "$BASE$path"
done
