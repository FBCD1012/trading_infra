#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_ten_minute_pricing_source.sh"

bash -n "$SCRIPT"
help="$(bash "$SCRIPT" --help)"
grep -q -- '--liquidity-url' <<<"$help"
grep -q -- '--database' <<<"$help"
grep -q -- '--stale-after-ms' <<<"$help"
grep -q 'ten-minute-pricing-source' "$SCRIPT"

if grep -Eq 'liquidity-serve|polymarket|crowd-entry|formal.trade|cargo (run|build)' "$SCRIPT"; then
  printf 'pricing source launcher must only attach to existing Liquidity facts\n' >&2
  exit 1
fi

fixture="$(mktemp -d "${TMPDIR:-/tmp}/pricing-source-takeover.XXXXXX")"
old_owner_pid=""
cleanup() {
  if [[ -n "$old_owner_pid" ]] && kill -0 "$old_owner_pid" 2>/dev/null; then
    kill "$old_owner_pid" 2>/dev/null || true
    wait "$old_owner_pid" 2>/dev/null || true
  fi
  rm -rf "$fixture"
}
trap cleanup EXIT

mkdir -p "$fixture/scripts" "$fixture/lock" "$fixture/bin"
printf 'dry_run: true\n' >"$fixture/config.yaml"
cat >"$fixture/scripts/start_ten_minute_pricing_source.sh" <<'EOF'
#!/usr/bin/env bash
trap 'exit 0' TERM INT
while true; do sleep 1; done
EOF
chmod +x "$fixture/scripts/start_ten_minute_pricing_source.sh"
"$fixture/scripts/start_ten_minute_pricing_source.sh" &
old_owner_pid=$!
printf '%s\n' "$old_owner_pid" >"$fixture/lock/pid"

cat >"$fixture/runtime" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >"$fixture/runtime-invocation"
EOF
chmod +x "$fixture/runtime"

cat >"$fixture/bin/ps" <<EOF
#!/usr/bin/env bash
if [[ "\$*" == *'command='* ]]; then
  printf '%s\n' "$fixture/scripts/start_ten_minute_pricing_source.sh"
elif [[ "\$*" == *'stat='* ]]; then
  pid=""
  while [[ \$# -gt 0 ]]; do
    if [[ "\$1" == '-p' ]]; then pid="\$2"; break; fi
    shift
  done
  kill -0 "\$pid" 2>/dev/null && printf '%s\n' 'S'
fi
EOF
chmod +x "$fixture/bin/ps"

PATH="$fixture/bin:$PATH" TEN_MINUTE_PRICING_SOURCE_LOCK_DIR="$fixture/lock" \
  bash "$SCRIPT" \
    --binary "$fixture/runtime" \
    --config "$fixture/config.yaml" \
    --takeover-stale

if kill -0 "$old_owner_pid" 2>/dev/null; then
  printf 'stale pricing owner was not stopped before takeover\n' >&2
  exit 1
fi
grep -q 'ten-minute-pricing-source' "$fixture/runtime-invocation"

printf 'ten-minute pricing source launcher isolation: PASS\n'
