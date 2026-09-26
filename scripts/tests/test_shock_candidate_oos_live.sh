#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$ROOT_DIR/scripts/start_shock_candidate_oos_live.sh"
SOURCE="$ROOT_DIR/crates/trading-research/src/bin/shock_candidate_oos.rs"
source "$ROOT_DIR/scripts/lib/process_tree.sh"

grep -q 'shock_candidate_future_oos_v3' "$SCRIPT"
grep -q 'failed_retest_thresholds_v1_20260921_01/thresholds.json' "$SCRIPT"
grep -q 'shock_candidate_future_oos_v6_5a202321f0ad' "$SCRIPT"
grep -q 'shock_candidate_future_oos_v6_history' "$SCRIPT"
grep -q -- '--failed-retest-thresholds' "$SCRIPT"
grep -q -- '--failed-retest-output-dir' "$SCRIPT"
grep -q -- '--failed-retest-history-report' "$SCRIPT"
grep -q 'replay_failed_retest_v6' "$SCRIPT"
grep -q 'dynamic_wall_protocol' "$SOURCE"
grep -q 'EventShock/FailedRetest V6旁路' "$SOURCE"
grep -q 'dynamic_wall_affects_trigger.*false' "$SOURCE"
grep -q 'validate_existing_failed_retest_identity' "$SOURCE"
grep -q '永久配置或身份错误，不再自动重启' "$SCRIPT"

TEST_DIR="$(mktemp -d)"
cleanup_parallel_fixture() {
  local pid pid_file
  for pid in "${FIRST_PID:-}" "${SECOND_PID:-}" "${LAUNCHER_PID:-}"; do
    [[ -z "$pid" ]] || kill -KILL "$pid" 2>/dev/null || true
  done
  for pid_file in "$TEST_DIR/oos.pid" "$TEST_DIR/supervisor.pid"; do
    [[ -f "$pid_file" ]] || continue
    pid="$(cat "$pid_file")"
    [[ -z "$pid" ]] || kill -KILL "$pid" 2>/dev/null || true
  done
  rm -rf "$TEST_DIR"
}
trap cleanup_parallel_fixture EXIT

parallel_fixture() {
  local marker="$1"
  trap 'printf "%s\n" "term" >"'$marker'"; sleep 1; exit 0' TERM
  while true; do sleep 0.05; done
}

parallel_fixture "$TEST_DIR/first.term" & FIRST_PID=$!
parallel_fixture "$TEST_DIR/second.term" & SECOND_PID=$!
sleep 0.1
started_ms="$(python3 -c 'import time; print(int(time.monotonic() * 1000))')"
stop_process_trees_parallel 3 "$FIRST_PID" "$SECOND_PID"
finished_ms="$(python3 -c 'import time; print(int(time.monotonic() * 1000))')"
elapsed_ms=$((finished_ms - started_ms))

[[ -f "$TEST_DIR/first.term" && -f "$TEST_DIR/second.term" ]]
((elapsed_ms < 1800)) || {
  printf 'parallel shutdown accumulated child grace periods: %sms\n' "$elapsed_ms" >&2
  exit 1
}
! process_is_running "$FIRST_PID"
! process_is_running "$SECOND_PID"

set +e
empty_cleanup_output="$(SHOCK_OOS_ARTIFACT="$TEST_DIR/missing-artifact.json" bash "$SCRIPT" 2>&1)"
empty_cleanup_status=$?
set -e
if [[ "$empty_cleanup_status" != "78" || "$empty_cleanup_output" == *"unbound variable"* ]]; then
  printf 'empty preflight cleanup was not safe (status=%s):\n%s\n' \
    "$empty_cleanup_status" "$empty_cleanup_output" >&2
  exit 1
fi

mkdir -p "$TEST_DIR/bin" "$TEST_DIR/runtime/logs"
printf '%s\n' artifact >"$TEST_DIR/artifact.json"
printf '%s\n' thresholds >"$TEST_DIR/thresholds.json"
printf '%s\n' history >"$TEST_DIR/history-report.json"
printf '%s\n' config >"$TEST_DIR/config.yaml"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'for arg in "$@"; do' \
  '  case "$arg" in' \
  '    */v1/health) printf "{\"protocol\":\"binance-rest-gateway-v2\"}\\n"; exit 0 ;;' \
  '    */v1/status)' \
  '      if [[ "${FIXTURE_GATEWAY_COOLDOWN:-0}" == "1" ]]; then' \
  '        printf "{\"cooldown_until_ms\":9999999999999,\"cooldown_reason\":\"http_418\"}\\n"' \
  '      else' \
  '        printf "{\"cooldown_until_ms\":null}\\n"' \
  '      fi' \
  '      exit 0 ;;' \
  '    */v1/liquidity/health|*/v2/liquidity/health) printf "{}\\n"; exit 0 ;;' \
  '  esac' \
  'done' \
  'exit 0' >"$TEST_DIR/bin/curl"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'if [[ " $* " == *" --validate-only "* ]]; then exit 0; fi' \
  'printf "%s\\n" "$$" >"$FIXTURE_DIR/oos.pid"' \
  'trap '\''printf "term\\n" >"$FIXTURE_DIR/oos.term"; exit 0'\'' TERM INT HUP' \
  'while true; do sleep 0.05; done' >"$TEST_DIR/bin/fake-oos"

printf '%s\n' \
  '#!/usr/bin/env bash' \
  'printf "%s\\n" "$$" >"$FIXTURE_DIR/supervisor.pid"' \
  'trap '\''printf "term\\n" >"$FIXTURE_DIR/supervisor.term"; exit 0'\'' TERM INT HUP' \
  'while true; do sleep 0.05; done' >"$TEST_DIR/bin/fake-supervisor"

printf '%s\n' '#!/usr/bin/env bash' 'exit 0' >"$TEST_DIR/bin/fake-liquidity"
chmod +x "$TEST_DIR/bin/curl" "$TEST_DIR/bin/fake-oos" "$TEST_DIR/bin/fake-supervisor" "$TEST_DIR/bin/fake-liquidity"

set +e
cooldown_cleanup_output="$(
  PATH="$TEST_DIR/bin:$PATH" \
  FIXTURE_GATEWAY_COOLDOWN=1 \
  FIXTURE_DIR="$TEST_DIR" \
  TRADING_RUNTIME_ROOT="$TEST_DIR/runtime" \
  SHOCK_OOS_ARTIFACT="$TEST_DIR/artifact.json" \
  FAILED_RETEST_THRESHOLDS="$TEST_DIR/thresholds.json" \
  FAILED_RETEST_HISTORY_REPORT="$TEST_DIR/history-report.json" \
  CONFIG_PATH="$TEST_DIR/config.yaml" \
  BINANCE_REST_GATEWAY_BIND="127.0.0.1:19877" \
  SHOCK_OOS_LIQUIDITY_BINARY="$TEST_DIR/bin/fake-liquidity" \
  SHOCK_OOS_BINARY="$TEST_DIR/bin/fake-oos" \
  SHOCK_OOS_SUPERVISOR_BINARY="$TEST_DIR/bin/fake-supervisor" \
  bash "$SCRIPT" 2>&1
)"
cooldown_cleanup_status=$?
set -e
if [[ "$cooldown_cleanup_status" != "75" \
  || "$cooldown_cleanup_output" != *"Binance REST cooling_down"* \
  || "$cooldown_cleanup_output" == *"unbound variable"* ]]; then
  printf 'REST cooldown cleanup was not safe (status=%s):\n%s\n' \
    "$cooldown_cleanup_status" "$cooldown_cleanup_output" >&2
  exit 1
fi

python3 - "$SCRIPT" "$TEST_DIR" <<'PY'
import os
import signal
import subprocess
import sys
import time
from pathlib import Path

script = Path(sys.argv[1])
root = Path(sys.argv[2])
env = os.environ.copy()
env.update({
    "PATH": f"{root / 'bin'}:{env['PATH']}",
    "FIXTURE_DIR": str(root),
    "TRADING_RUNTIME_ROOT": str(root / "runtime"),
    "SHOCK_OOS_ARTIFACT": str(root / "artifact.json"),
    "SHOCK_OOS_OUTPUT_DIR": str(root / "runtime/oos"),
    "FAILED_RETEST_THRESHOLDS": str(root / "thresholds.json"),
    "FAILED_RETEST_OUTPUT_DIR": str(root / "runtime/v6"),
    "FAILED_RETEST_HISTORY_REPORT": str(root / "history-report.json"),
    "CONFIG_PATH": str(root / "config.yaml"),
    "BINANCE_REST_GATEWAY_BIND": "127.0.0.1:19877",
    "SHOCK_OOS_LIQUIDITY_BINARY": str(root / "bin/fake-liquidity"),
    "SHOCK_OOS_BINARY": str(root / "bin/fake-oos"),
    "SHOCK_OOS_SUPERVISOR_BINARY": str(root / "bin/fake-supervisor"),
})
with (root / "launcher.log").open("wb") as output:
    process = subprocess.Popen(["bash", str(script)], env=env, stdout=output, stderr=subprocess.STDOUT)
    try:
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            if (root / "oos.pid").exists() and (root / "supervisor.pid").exists():
                break
            if process.poll() is not None:
                raise SystemExit(f"launcher exited before children started: {process.returncode}")
            time.sleep(0.05)
        else:
            raise SystemExit("launcher children did not start")

        process.send_signal(signal.SIGINT)
        status = process.wait(timeout=5)
        if status != 130:
            raise SystemExit(f"expected launcher status 130, got {status}")
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
PY

[[ -f "$TEST_DIR/oos.term" && -f "$TEST_DIR/supervisor.term" ]]
! process_is_running "$(cat "$TEST_DIR/oos.pid")"
! process_is_running "$(cat "$TEST_DIR/supervisor.pid")"
grep -q '正在并行排空自有进程' "$TEST_DIR/launcher.log"
grep -q '所有自有进程已安全退出' "$TEST_DIR/launcher.log"

printf 'shock candidate OOS V3 + state-boundary FailedRetest V6 launcher contract: ok\n'
