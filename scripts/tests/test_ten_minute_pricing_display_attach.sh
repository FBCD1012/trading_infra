#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
TEST_DIR="$(mktemp -d)"
DISPLAY_PID=""
SENTINEL_PID=""

cleanup() {
  [[ -z "$DISPLAY_PID" ]] || kill "$DISPLAY_PID" 2>/dev/null || true
  [[ -z "$DISPLAY_PID" ]] || wait "$DISPLAY_PID" 2>/dev/null || true
  [[ -z "$SENTINEL_PID" ]] || kill "$SENTINEL_PID" 2>/dev/null || true
  [[ -z "$SENTINEL_PID" ]] || wait "$SENTINEL_PID" 2>/dev/null || true
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

mkdir -p "$TEST_DIR/bin"
cat > "$TEST_DIR/bin/curl" <<'SCRIPT'
#!/bin/bash
[[ "${TEST_HEALTHY:-0}" == "1" ]]
SCRIPT
chmod +x "$TEST_DIR/bin/curl"

cat > "$TEST_DIR/bin/bash" <<'SCRIPT'
#!/bin/bash
if [[ "${1:-}" == "${TEST_FAKE_LAUNCHER:-}" ]]; then
  exec /bin/bash "$@"
fi
printf 'unexpected launcher: %s\n' "$*" >> "${TEST_UNEXPECTED_LAUNCHES:?}"
exit 0
SCRIPT
chmod +x "$TEST_DIR/bin/bash"

FAKE_LAUNCHER="$TEST_DIR/fake_all_strategy.sh"
cat > "$FAKE_LAUNCHER" <<'SCRIPT'
#!/usr/bin/env bash
printf '%s\n' "$$" > "${TEST_BACKEND_PID_PATH:?}"
trap 'exit 0' TERM INT
while true; do sleep 1; done
SCRIPT
chmod +x "$FAKE_LAUNCHER"

FAKE_RENDERER="$TEST_DIR/dashboard.py"
cat > "$FAKE_RENDERER" <<'PY'
import sys
print("[三模型] 测试状态" if "status" in sys.argv else "")
PY
printf '{}\n' > "$TEST_DIR/state.json"
printf '{}\n' > "$TEST_DIR/report.json"

wait_for_file() {
  local path="$1"
  local attempt
  for attempt in $(seq 1 30); do
    [[ -f "$path" ]] && return 0
    sleep 0.1
  done
  return 1
}

sleep 30 &
SENTINEL_PID=$!
PATH="$TEST_DIR/bin:$PATH" \
TEST_HEALTHY=1 \
TEST_FAKE_LAUNCHER="$FAKE_LAUNCHER" \
TEST_UNEXPECTED_LAUNCHES="$TEST_DIR/unexpected.log" \
TEST_BACKEND_PID_PATH="$TEST_DIR/backend.pid" \
ALL_STRATEGY_LAUNCHER="$FAKE_LAUNCHER" \
M2_DASHBOARD_RENDERER="$FAKE_RENDERER" \
M2_LIVE_STATE_PATH="$TEST_DIR/state.json" \
M2_REPORT_PATH="$TEST_DIR/report.json" \
DISPLAY_INTERVAL_SEC=1 \
DISPLAY_HEARTBEAT_SEC=60 \
  /bin/bash "$ROOT_DIR/scripts/start_ten_minute_pricing_display.sh" \
    >"$TEST_DIR/attach.out" 2>&1 &
DISPLAY_PID=$!
sleep 0.4
kill "$DISPLAY_PID" 2>/dev/null || true
wait "$DISPLAY_PID" 2>/dev/null || true
DISPLAY_PID=""

[[ ! -e "$TEST_DIR/backend.pid" ]]
[[ ! -s "$TEST_DIR/unexpected.log" ]]
kill -0 "$SENTINEL_PID"

PATH="$TEST_DIR/bin:$PATH" \
TEST_HEALTHY=0 \
TEST_FAKE_LAUNCHER="$FAKE_LAUNCHER" \
TEST_UNEXPECTED_LAUNCHES="$TEST_DIR/unexpected.log" \
TEST_BACKEND_PID_PATH="$TEST_DIR/backend.pid" \
ALL_STRATEGY_LAUNCHER="$FAKE_LAUNCHER" \
M2_DASHBOARD_RENDERER="$FAKE_RENDERER" \
M2_LIVE_STATE_PATH="$TEST_DIR/state.json" \
M2_REPORT_PATH="$TEST_DIR/report.json" \
DISPLAY_INTERVAL_SEC=1 \
DISPLAY_HEARTBEAT_SEC=60 \
  /bin/bash "$ROOT_DIR/scripts/start_ten_minute_pricing_display.sh" \
    >"$TEST_DIR/start.out" 2>&1 &
DISPLAY_PID=$!
wait_for_file "$TEST_DIR/backend.pid"
BACKEND_PID="$(tr -d '[:space:]' < "$TEST_DIR/backend.pid")"
kill -0 "$BACKEND_PID"
kill "$DISPLAY_PID"
wait "$DISPLAY_PID" 2>/dev/null || true
DISPLAY_PID=""

if kill -0 "$BACKEND_PID" 2>/dev/null; then
  echo "display-owned backend is still running after display cleanup" >&2
  exit 1
fi

echo "ten-minute pricing display attach test passed"
