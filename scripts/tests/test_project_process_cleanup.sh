#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/project_process_cleanup.sh"

TEST_DIR="$(mktemp -d)"
PROJECT_ROOT="$TEST_DIR/project"
PROCESS_PID=""

cleanup() {
  [[ -n "$PROCESS_PID" ]] && kill -KILL "$PROCESS_PID" 2>/dev/null || true
  wait "$PROCESS_PID" 2>/dev/null || true
  rm -rf "$TEST_DIR"
}
trap cleanup EXIT

mkdir -p "$PROJECT_ROOT/target/release"
cat > "$PROJECT_ROOT/target/release/trading_system" <<'SCRIPT'
#!/usr/bin/env bash
trap '' TERM
sleep 30 &
while true; do sleep 1; done
SCRIPT
chmod +x "$PROJECT_ROOT/target/release/trading_system"

(
  cd "$PROJECT_ROOT"
  exec target/release/trading_system liquidity-serve
) &
PROCESS_PID=$!

stop_verified_project_process_tree "$PROCESS_PID" "$PROJECT_ROOT" 1

if kill -0 "$PROCESS_PID" 2>/dev/null; then
  echo "verified project process survived bounded cleanup" >&2
  exit 1
fi

echo "project process cleanup test passed"
