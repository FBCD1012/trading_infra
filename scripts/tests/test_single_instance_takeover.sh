#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/single_instance.sh"

TEST_DIR="$(mktemp -d)"
OWNER_PID=""
MISMATCH_PID=""

cleanup() {
  [[ -n "$OWNER_PID" ]] && kill -KILL "$OWNER_PID" 2>/dev/null || true
  [[ -n "$MISMATCH_PID" ]] && kill -KILL "$MISMATCH_PID" 2>/dev/null || true
  wait "$OWNER_PID" 2>/dev/null || true
  wait "$MISMATCH_PID" 2>/dev/null || true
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
mkdir "$TEST_DIR/live.lock"
printf '%s\n' "$OWNER_PID" > "$TEST_DIR/live.lock/pid"

verified_owner="$(verified_single_instance_owner_pid "$TEST_DIR/live.lock" "start_all_strategy_research.sh")"
[[ "$verified_owner" == "$OWNER_PID" ]]

sleep 30 &
MISMATCH_PID=$!
mkdir "$TEST_DIR/mismatch.lock"
printf '%s\n' "$MISMATCH_PID" > "$TEST_DIR/mismatch.lock/pid"
if verified_single_instance_owner_pid "$TEST_DIR/mismatch.lock" "start_all_strategy_research.sh" >/dev/null 2>&1; then
  echo "mismatched owner must not be verified" >&2
  exit 1
fi

acquire_single_instance_takeover_guard "$TEST_DIR/live.lock"
if acquire_single_instance_takeover_guard "$TEST_DIR/live.lock" >/dev/null 2>&1; then
  echo "second takeover guard acquisition must fail" >&2
  exit 1
fi
release_single_instance_takeover_guard "$TEST_DIR/live.lock"

echo "single-instance owner verification tests passed"
