#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/single_instance.sh"

TEST_DIR="$(mktemp -d)"
OWNER_PID=""

cleanup() {
  [[ -n "$OWNER_PID" ]] && kill -KILL "$OWNER_PID" 2>/dev/null || true
  wait "$OWNER_PID" 2>/dev/null || true
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

OWNER_SCRIPT="$TEST_DIR/start_all_strategy_research.sh"
cat > "$OWNER_SCRIPT" <<'SCRIPT'
#!/usr/bin/env bash
trap 'exit 0' TERM INT
while true; do sleep 1; done
SCRIPT
chmod +x "$OWNER_SCRIPT"

"$OWNER_SCRIPT" &
OWNER_PID=$!
mkdir "$TEST_DIR/all_strategy.lock"
printf '%s\n' "$OWNER_PID" > "$TEST_DIR/all_strategy.lock/pid"

replace_live_single_instance_lock \
  "$TEST_DIR/all_strategy.lock" \
  "start_all_strategy_research.sh" \
  2

if kill -0 "$OWNER_PID" 2>/dev/null; then
  echo "old complete session is still running" >&2
  exit 1
fi
[[ "$(tr -d '[:space:]' < "$TEST_DIR/all_strategy.lock/pid")" == "$$" ]]

echo "all-strategy takeover test passed"
