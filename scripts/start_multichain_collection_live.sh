#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/shock_oos_lease.sh"
export TRADING_RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-$ROOT_DIR}"
RUNTIME_ROOT="$TRADING_RUNTIME_ROOT"
COLLECTION_DIR="${MULTICHAIN_COLLECTION_DIR:-}"
COLLECTION_DIR_EXPLICIT=0
if [[ -n "$COLLECTION_DIR" ]]; then COLLECTION_DIR_EXPLICIT=1; fi
COLLECTION_GENERATION_ROOT="${MULTICHAIN_COLLECTION_GENERATION_ROOT:-$RUNTIME_ROOT/logs/continuous_depth_collection_generations}"
COLLECTION_REGISTRY="${MULTICHAIN_COLLECTION_REGISTRY:-$RUNTIME_ROOT/logs/continuous_collection_registry_v1.json}"
COLLECTION_LEGACY_REPORT="${MULTICHAIN_COLLECTION_LEGACY_REPORT:-$RUNTIME_ROOT/logs/continuous_depth_collection_v3/continuous_depth/report.json}"
COLLECTION_REGISTRY_HELPER="$ROOT_DIR/scripts/lib/continuous_collection_registry.py"
COLLECTION_ARTIFACT="${MULTICHAIN_COLLECTION_ARTIFACT:-$RUNTIME_ROOT/artifacts/research/v3_full_dynamic_live_20261005_v1/model.json}"
COLLECTION_BINARY="${MULTICHAIN_COLLECTION_BINARY:-$RUNTIME_ROOT/target/release/fixed_joint_probability_oos}"
CONTINUOUS_LAUNCHER="${MULTICHAIN_CONTINUOUS_LAUNCHER:-$ROOT_DIR/scripts/start_continuous_depth_collection_live.sh}"
SHOCK_LAUNCHER="${MULTICHAIN_SHOCK_LAUNCHER:-$ROOT_DIR/scripts/start_shock_candidate_oos_live.sh}"
COLLECTION_LOG="${MULTICHAIN_COLLECTION_LOG:-$RUNTIME_ROOT/logs/multichain_continuous.log}"
COLLECTION_MINIMUM_FREE_BYTES="${MULTICHAIN_COLLECTION_MINIMUM_FREE_BYTES:-16106127360}"
STARTUP_TIMEOUT="${MULTICHAIN_STARTUP_TIMEOUT_SEC:-0}"
SHUTDOWN_TIMEOUT="${MULTICHAIN_SHUTDOWN_TIMEOUT_SEC:-50}"
COLLECTION_PID=""; SHOCK_PID=""
SHUTDOWN_STARTED=0
SHUTDOWN_PENDING=0

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
  printf '%s\n' 'Usage: bash scripts/start_multichain_collection_live.sh' \
    '成交基线 / Wall / V6 / 动态成交 / 连续半径；共用行情源，1000仅为观察里程碑。' \
    '同目录连续采集通过现有安全启动器优雅替换；Ctrl-C仅停止本次自有进程。'
  exit 0
fi
[[ $# == 0 ]] || { printf '[失败] 不支持的位置参数\n' >&2; exit 2; }
[[ "$STARTUP_TIMEOUT" =~ ^[0-9]+$ && "$SHUTDOWN_TIMEOUT" =~ ^[1-9][0-9]*$ ]] || exit 2
[[ -x "$COLLECTION_BINARY" && -f "$CONTINUOUS_LAUNCHER" && -f "$SHOCK_LAUNCHER" && -f "$COLLECTION_REGISTRY_HELPER" ]] || {
  printf '[失败] 缺少采集二进制或启动脚本，请先构建\n' >&2; exit 78;
}
command -v python3 >/dev/null || exit 78

if ((COLLECTION_DIR_EXPLICIT == 0)); then
  generation_key="$("$COLLECTION_BINARY" \
    --artifact "$COLLECTION_ARTIFACT" \
    --output-dir "$COLLECTION_GENERATION_ROOT" \
    --collect-continuous-depth \
    --print-collection-generation-key)"
  [[ "$generation_key" =~ ^model-[0-9a-f]{64}-build-[0-9a-f]{64}$ ]] || {
    printf '[失败] 采集器返回无效代际身份: %s\n' "$generation_key" >&2; exit 78;
  }
  COLLECTION_DIR="$COLLECTION_GENERATION_ROOT/$generation_key"
  export SHOCK_OOS_CONTINUOUS_REPORT="$COLLECTION_REGISTRY"
  printf '[代际] 自动选择 %s｜旧采集只读保留\n' "$generation_key"
else
  export SHOCK_OOS_CONTINUOUS_REPORT="$COLLECTION_DIR/continuous_depth/report.json"
fi

shutdown_progress() {
  if [[ -t 2 ]]; then
    printf '\r\033[2K[停止] %s · 已等待%ss · 保留未发布归档，不强杀写线程' \
      "$1" "$((SECONDS - SHUTDOWN_STARTED))" >&2
  fi
}

stop_coordinator() {
  local pid="$1" phase="$2" started=$SECONDS child_status=0
  # Each existing launcher knows its owned workers and drains/reaps them.
  # A recursive outer snapshot would also capture the intentionally persistent
  # shared REST gateway, mistaking it for an uncooperative owned worker.
  request_process_stop "$pid" TERM
  while process_is_running "$pid"; do
    shutdown_progress "$phase"
    if ((SECONDS - started >= SHUTDOWN_TIMEOUT)); then
      SHUTDOWN_PENDING=1
      printf '\n[停止失败] 自有协调器尚未完成排空 pid=%s；未强杀、未删除锁\n' "$pid" >&2
      return 1
    fi
    interruptible_sleep 1
  done
  wait "$pid" || child_status=$?
  case "$child_status" in
    0|130|143) return 0 ;;
    *)
      printf '\n[退出异常] %s · pid=%s · 退出码=%s；已退出，数据完整性需检查日志\n' "$phase" "$pid" "$child_status" >&2
      return 1
      ;;
  esac
}

cleanup() {
  local status=$? drain_failed=0
  begin_process_cleanup
  SHUTDOWN_STARTED=$SECONDS
  if [[ -n "$SHOCK_PID$COLLECTION_PID" && ! -t 2 ]]; then
    printf '[停止] 排空样本与行情并保存检查点；未发布归档留待下次恢复\n' >&2
  fi
  # First stop sample consumers; only then stop the collector/source owner.
  if [[ -n "$SHOCK_PID" ]]; then
    stop_coordinator "$SHOCK_PID" '停止样本消费者' || drain_failed=1
  fi
  if [[ -n "$COLLECTION_PID" ]]; then
    stop_coordinator "$COLLECTION_PID" '保存行情与采集检查点' || drain_failed=1
  fi
  if [[ -n "$SHOCK_PID$COLLECTION_PID" ]]; then
    if [[ -t 2 ]]; then printf '\r\033[2K' >&2; fi
    if ((drain_failed == 0)); then
      printf '[停止] 所有自有进程已安全退出 · %ss · 未发布归档下次恢复\n' "$((SECONDS - SHUTDOWN_STARTED))" >&2
    elif ((SHUTDOWN_PENDING != 0)); then
      printf '[停止未完成] 自有协调器仍未退出；未强杀、未删除数据和锁，请检查采集日志\n' >&2
      case "$status" in 0|130|143) status=1 ;; esac
    else
      printf '[停止完成·有异常] 自有协调器均已退出，但存在失败退出码；子任务排空及数据完整性请检查日志，未删除数据或锁\n' >&2
      case "$status" in 0|130|143) status=1 ;; esac
    fi
  fi
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

# Both consumers validate before the existing collector can be replaced.
python3 "$ROOT_DIR/scripts/lib/collection_disk_preflight.py" "$COLLECTION_DIR" "$COLLECTION_MINIMUM_FREE_BYTES"
"$COLLECTION_BINARY" --artifact "$COLLECTION_ARTIFACT" --output-dir "$COLLECTION_DIR" --collect-continuous-depth --validate-only
bash "$SHOCK_LAUNCHER" --validate-only
shock_oos_acquire_launcher_lease \
  "${SHOCK_OOS_OUTPUT_DIR:-$RUNTIME_ROOT/logs/shock_candidate_future_oos_v3}" \
  "${SHOCK_OOS_SUPERVISOR_DIR:-$RUNTIME_ROOT/logs/shock_candidate_supervisor_v1}"
mkdir -p "$(dirname "$COLLECTION_LOG")"
PROCESS_STOP_REPORT_OWNER=outer PROCESS_STOP_FORCE=0 \
  FIXED_JOINT_BINARY="$COLLECTION_BINARY" FIXED_JOINT_WALL_CANDIDATE="" \
  bash "$CONTINUOUS_LAUNCHER" --artifact "$COLLECTION_ARTIFACT" --output-dir "$COLLECTION_DIR" --collection-minimum-free-bytes "$COLLECTION_MINIMUM_FREE_BYTES" \
    >"$COLLECTION_LOG" 2>&1 8>&- 9>&- &
COLLECTION_PID=$!
printf '[启动] 动态成交＋连续半径采集 · 仅采集不训练 · 日志 %s\n' "$COLLECTION_LOG"
started=$SECONDS
CURRENT_COLLECTION_REPORT="$COLLECTION_DIR/continuous_depth/report.json"
until python3 "$ROOT_DIR/scripts/lib/collection_ready.py" "$CURRENT_COLLECTION_REPORT" "$COLLECTION_PID"; do
  if [[ -t 1 ]]; then
    printf '\r\033[2K[预热] 等待本次采集报告 · 已等待%ss · 冷却/上游详情见采集日志' "$((SECONDS - started))"
  fi
  if ! process_is_running "$COLLECTION_PID"; then
    status=0; wait "$COLLECTION_PID" || status=$?
    tail -n 12 "$COLLECTION_LOG" >&2 || true
    ((status != 0)) || status=1
    exit "$status"
  fi
  if ((STARTUP_TIMEOUT > 0 && SECONDS - started >= STARTUP_TIMEOUT)); then
    printf '[失败] 等待本次采集报告超时；未启动其他样本消费者\n' >&2; exit 1
  fi
  # Gateway cooldown and source preheat are bounded/handled by the child launcher.
  interruptible_sleep 1
done
[[ ! -t 1 ]] || printf '\r\033[2K'
if ((COLLECTION_DIR_EXPLICIT == 0)); then
  registry_args=(
    write
    --registry "$COLLECTION_REGISTRY"
    --current-report "$CURRENT_COLLECTION_REPORT"
    --generation-root "$COLLECTION_GENERATION_ROOT"
  )
  if [[ -f "$COLLECTION_LEGACY_REPORT" ]]; then
    registry_args+=(--legacy-report "$COLLECTION_LEGACY_REPORT")
  fi
  python3 "$COLLECTION_REGISTRY_HELPER" "${registry_args[@]}"
fi
printf '[就绪] 原多链进度＋动态成交＋连续半径 · 达到1000继续采集 · 不自动训练\n'
PROCESS_STOP_REPORT_OWNER=outer PROCESS_STOP_FORCE=0 bash "$SHOCK_LAUNCHER" &
SHOCK_PID=$!
while process_is_running "$SHOCK_PID" && process_is_running "$COLLECTION_PID"; do
  interruptible_sleep 1
done
if ! process_is_running "$SHOCK_PID"; then
  status=0; wait "$SHOCK_PID" || status=$?; exit "$status"
fi
status=0; wait "$COLLECTION_PID" || status=$?
printf '[失败] 动态成交/连续半径采集退出；停止本次其他样本消费者\n' >&2
# Surface the causal error once, not the rolling progress panel from its log.
failure_reason="$(awk '/^Error:/ { reason = $0 } END { if (reason != "") print reason }' "$COLLECTION_LOG" 2>/dev/null || true)"
if [[ -n "$failure_reason" ]]; then printf '[原因] %s\n' "$failure_reason" >&2; fi
((status != 0)) || status=1
exit "$status"
