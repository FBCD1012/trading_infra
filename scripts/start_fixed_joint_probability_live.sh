#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
# Give process ownership checks one canonical command even for `bash scripts/...`.
if [[ "${BASH_SOURCE[0]}" != "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" ]]; then
  exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"
fi
source "$ROOT_DIR/scripts/lib/process_tree.sh"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
ARTIFACT="${FIXED_JOINT_ARTIFACT:-$RUNTIME_ROOT/artifacts/research_runs/fixed_direction_path_joint_vision_20260917_01/model.json}"
WALL_CANDIDATE="${FIXED_JOINT_WALL_CANDIDATE:-}"
JOINT_VERBOSE=0
CONTINUOUS_DEPTH_COLLECTION=0
COLLECTION_MINIMUM_FREE_BYTES=16106127360
CONFIG_PATH="${CONFIG_PATH:-$ROOT_DIR/config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
LIQUIDITY_BINARY="${FIXED_JOINT_LIQUIDITY_BINARY:-$RUNTIME_ROOT/target/release/trading_system}"
COLLECTOR_BINARY="${FIXED_JOINT_BINARY:-$RUNTIME_ROOT/target/release/fixed_joint_probability_oos}"
GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$RUNTIME_ROOT/target/release/binance_rest_gateway}"
GATEWAY_BIND="${BINANCE_REST_GATEWAY_BIND:-127.0.0.1:18787}"
OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$RUNTIME_ROOT/logs/fixed_joint_future_oos_v2}"
UPSTREAM_LOG="${FIXED_JOINT_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/fixed_joint_upstream.log}"
STARTUP_TIMEOUT_SEC="${FIXED_JOINT_STARTUP_TIMEOUT_SEC:-180}"
RESTART_TIMEOUT_SEC="${FIXED_JOINT_RESTART_TIMEOUT_SEC:-60}"
RESTART_PID=""
NO_REPLACE=0
GATEWAY_PID=""; GATEWAY_OWNED=0; LIQUIDITY_PID=""; LIQUIDITY_OWNED=0; COLLECTOR_PID=""
export TRADING_SESSION_ID="${TRADING_SESSION_ID:-fixed-joint-$(date -u +%Y%m%dT%H%M%SZ)-$$-${RANDOM}}"
export TRADING_OBSERVABILITY_TERMINAL=0

usage() {
  printf '%s\n' \
    "Usage: scripts/start_fixed_joint_probability_live.sh [options]" "" \
    "One command owns Liquidity + Wall V2 + Frozen Interaction Joint OOS." \
    "Re-running gracefully replaces the same output session; shared services are preserved." \
    "Ctrl-C stops every owned process." "" \
    "  --artifact PATH" "  --wall-candidate PATH" "  --config PATH" "  --bind ADDR" "  --gateway-bind ADDR" "  --gateway-binary PATH" \
    "  --liquidity-binary PATH" \
    "  --collector-binary PATH" "  --output-dir PATH" "  --upstream-log PATH" \
    "  --startup-timeout-sec N" "  --restart-timeout-sec N (default: 60, no forced takeover)" \
    "  --collect-continuous-depth (indefinite exact phase evidence, no enhancement)" \
    "  --collection-minimum-free-bytes N (default: 15 GiB; stops, never deletes)" \
    "  --no-replace (refuse existing owners without stopping them)" \
    "  --verbose (show saved wall/trade evidence)" "  -h, --help"
}
while [[ $# -gt 0 ]]; do
  case "$1" in
    --artifact) ARTIFACT="${2:?missing value}"; shift 2 ;;
    --wall-candidate) WALL_CANDIDATE="${2:?missing value}"; shift 2 ;;
    --verbose) JOINT_VERBOSE=1; shift ;;
    --collect-continuous-depth) CONTINUOUS_DEPTH_COLLECTION=1; shift ;;
    --collection-minimum-free-bytes) COLLECTION_MINIMUM_FREE_BYTES="${2:?missing value}"; shift 2 ;;
    --config) CONFIG_PATH="${2:?missing value}"; shift 2 ;;
    --bind) BIND_ADDR="${2:?missing value}"; shift 2 ;;
    --gateway-bind) GATEWAY_BIND="${2:?missing value}"; shift 2 ;;
    --gateway-binary) GATEWAY_BINARY="${2:?missing value}"; shift 2 ;;
    --liquidity-binary) LIQUIDITY_BINARY="${2:?missing value}"; shift 2 ;;
    --collector-binary) COLLECTOR_BINARY="${2:?missing value}"; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --upstream-log) UPSTREAM_LOG="${2:?missing value}"; shift 2 ;;
    --startup-timeout-sec) STARTUP_TIMEOUT_SEC="${2:?missing value}"; shift 2 ;;
    --restart-timeout-sec) RESTART_TIMEOUT_SEC="${2:?missing value}"; shift 2 ;;
    --no-replace) NO_REPLACE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$STARTUP_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ ]] || { printf 'startup timeout must be positive\n' >&2; exit 2; }
[[ "$RESTART_TIMEOUT_SEC" =~ ^[1-9][0-9]*$ ]] || { printf 'restart timeout must be positive\n' >&2; exit 2; }
[[ -f "$CONFIG_PATH" ]] || { printf 'config is missing: %s\n' "$CONFIG_PATH" >&2; exit 78; }
[[ -x "$LIQUIDITY_BINARY" ]] || { printf 'Liquidity binary is missing: %s\n' "$LIQUIDITY_BINARY" >&2; exit 78; }
[[ -x "$COLLECTOR_BINARY" ]] || { printf 'fixed joint binary is missing: %s\n' "$COLLECTOR_BINARY" >&2; exit 78; }

cleanup() {
  local status=$?
  local cleanup_pids=()
  begin_process_cleanup
  # A background helper makes Ctrl-C interruptible even while an old owner drains.
  if [[ -n "$RESTART_PID" ]]; then
    request_process_stop "$RESTART_PID" TERM
    wait "$RESTART_PID" 2>/dev/null || true
  fi
  # Ignore repeated Ctrl-C while durable writers drain; do not turn it into KILL.
  [[ -z "$COLLECTOR_PID" ]] || cleanup_pids+=("$COLLECTOR_PID")
  if ((LIQUIDITY_OWNED == 1)) && [[ -n "$LIQUIDITY_PID" ]]; then cleanup_pids+=("$LIQUIDITY_PID"); fi
  # Bash 3.2 + nounset cannot expand an empty array.
  if ((${#cleanup_pids[@]} > 0)); then
    if ! PROCESS_STOP_QUIET=1 PROCESS_STOP_FORCE=0 stop_process_trees_parallel 45 "${cleanup_pids[@]}"; then
      case "$status" in 0|130|143) status=1 ;; esac
    fi
  fi
  binance_rest_gateway_stop_owned
  exec 9>&-
  exit "$status"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP
[[ -f "$ARTIFACT" ]] || { printf 'joint artifact is missing: %s\n' "$ARTIFACT" >&2; exit 78; }
collector_command=("$COLLECTOR_BINARY" --wall-url "http://${BIND_ADDR}/v2/liquidity/snapshot")
if ((CONTINUOUS_DEPTH_COLLECTION == 1)); then
  collector_command+=(--collect-continuous-depth --collection-minimum-free-bytes "$COLLECTION_MINIMUM_FREE_BYTES")
fi
if ((JOINT_VERBOSE == 1)); then collector_command+=(--verbose); fi
if [[ -n "$WALL_CANDIDATE" ]]; then
  collector_command+=(--wall-candidate "$WALL_CANDIDATE")
fi
command -v python3 >/dev/null || { printf '[失败] 安全重启需要 python3\n' >&2; exit 78; }
if ((CONTINUOUS_DEPTH_COLLECTION == 1)); then
  python3 "$ROOT_DIR/scripts/lib/collection_disk_preflight.py" "$OUTPUT_DIR" "$COLLECTION_MINIMUM_FREE_BYTES"
fi
"${collector_command[@]}" --artifact "$ARTIFACT" --output-dir "$OUTPUT_DIR" --validate-only
mkdir -p "$OUTPUT_DIR"
OUTPUT_DIR="$(cd "$OUTPUT_DIR" && pwd -P)"
# Do not truncate or unlink this file: the kernel lease is tied to its inode.
exec 9<>"$OUTPUT_DIR/launcher.lock"
restart_options=()
if ((NO_REPLACE == 1)); then
  restart_options+=(--no-replace)
  export BINANCE_REST_GATEWAY_NO_REPLACE=1
fi
python3 "$ROOT_DIR/scripts/lib/joint_oos_restart.py" --fd 9 --owner-pid "$$" \
  --output-dir "$OUTPUT_DIR" --launcher "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" \
  --collector "$COLLECTOR_BINARY" --gateway "$GATEWAY_BINARY" --timeout-sec "$RESTART_TIMEOUT_SEC" ${restart_options[@]+"${restart_options[@]}"} &
RESTART_PID=$!
restart_status=0
wait "$RESTART_PID" || restart_status=$?
RESTART_PID=""
((restart_status == 0)) || exit "$restart_status"
BINANCE_REST_GATEWAY_BINARY="$GATEWAY_BINARY"
BINANCE_REST_GATEWAY_BIND="$GATEWAY_BIND"
gateway_status=0
binance_rest_gateway_wait_ready "$CONFIG_PATH" "$STARTUP_TIMEOUT_SEC" 9>&- || gateway_status=$?
[[ "$gateway_status" == "0" ]] || exit "$gateway_status"
GATEWAY_URL="$BINANCE_REST_GATEWAY_URL"
GATEWAY_PID="$BINANCE_REST_GATEWAY_PID"; GATEWAY_OWNED="$BINANCE_REST_GATEWAY_OWNED"
printf '[就绪] Binance REST共享网关 · %s\n' "$GATEWAY_URL"
SNAPSHOT_URL="http://${BIND_ADDR}/v1/liquidity/snapshot"
command -v python3 >/dev/null || { printf '[失败] 研究输入校验需要 python3\n' >&2; exit 78; }
# 0: ready; 1: unreachable; 2: compatible but warming/stale; 78: incompatible.
# Depth/bookTicker execution readiness is deliberately not a trade-model gate.
research_ready() {
  local body
  body="$(curl --silent --show-error --max-time 3 "$SNAPSHOT_URL" 2>/dev/null)" || return 1
  printf '%s' "$body" | python3 -c '
import sys,json,time,datetime,math
def millis(value):
    return int(datetime.datetime.fromisoformat(value.replace("Z","+00:00")).timestamp()*1000)
try:
    b=json.load(sys.stdin);t=b.get("agg_trade_transport")
    if b.get("schema_version")!="v1" or b.get("symbol")!="BTCUSDT" or not isinstance(t,dict) or t.get("schema_version")!="agg_trade_transport.v1":
        sys.exit(78)
    now=int(time.time()*1000)
    ready=0<=now-millis(b["generated_at"])<=2000 and 0<=now-t["observed_at_ms"]<=2000 and t["connected"] is True and t["outage_started_ms"] is None and isinstance(t["connected_at_ms"],int) and t["connected_at_ms"]<=t["observed_at_ms"]
    trades=b["snapshot"]["recent_agg_trades"]
    if not trades: sys.exit(2)
    last=trades[-1];price=float(last["price"])
    e=t.get("ingestion") or {}
    drained=(e.get("schema_version")=="agg_trade_ingestion.v1"
        and e.get("healthy") is True and isinstance(e.get("observed_at_ms"),int)
        and t["connected_at_ms"]<=e["observed_at_ms"]<=now and now-e["observed_at_ms"]<=2000
        and isinstance(e.get("received_sequence"),int) and e["received_sequence"]>0
        and e["received_sequence"]==e.get("durable_sequence")==e.get("consumed_sequence")
        and e.get("runtime_queue_frames")==0 and e.get("applied_trade_id")==last.get("aggregate_trade_id"))
    age=now-millis(last["ts"])
    ready=ready and age>=0 and (age<=3000 or drained) and math.isfinite(price) and price>0 and isinstance(last.get("aggregate_trade_id"),int)
    sys.exit(0 if ready else 2)
except (ValueError,TypeError,KeyError,OverflowError):
    sys.exit(78)
'
}
incompatible_source() {
  printf '[失败] 已有 Liquidity 缺少/不支持 agg_trade_transport；请手动重启最新行情二进制，不会替换共享进程\n' >&2
  exit 78
}
# Collection requires a producer that speaks the exact-price protocol, not a
# positive radius at the instant the launcher probes it. Freshness, coverage
# and a positive common radius remain per-window admission gates inside the
# collector; blocking startup on those transient facts can prevent collection
# from ever starting during an otherwise recoverable depth warm-up.
# 78 means an older/incompatible producer; 1 means temporarily unreachable.
continuous_protocol_compatible() {
  local body
  body="$(curl --include --silent --show-error --max-time 3 "http://${BIND_ADDR}/v2/liquidity/snapshot" 2>/dev/null)" || return 1
  printf '%s' "$body" | python3 -c '
import sys,json
try:
    headers,body=sys.stdin.read().replace("\r\n","\n").split("\n\n",1)
    headers={k.strip().lower():v.strip() for line in headers.splitlines() if ":" in line for k,v in [line.split(":",1)]}
    if not headers.get("x-trading-source-run-id"): sys.exit(78)
    if headers.get("x-trading-depth-capability")!="continuous-local-clock-v1": sys.exit(78)
    b=json.loads(body)
    if b.get("schema_version")!="liquidity_api_snapshot.v2" or b.get("symbol")!="BTCUSDT": sys.exit(78)
    d=b.get("adaptive_depth")
    # The producer omits optional adaptive_depth while the reconstructed book
    # warms.  The immutable capability header proves protocol support; an
    # absent value is therefore a transient empty state, not an old binary.
    if d is None: sys.exit(0)
    if not isinstance(d,dict) or d.get("schema_version")!="adaptive_depth.v1": sys.exit(78)
    clock=d.get("local_clock")
    if clock is None: sys.exit(2)
    if not isinstance(clock,dict) or clock.get("schema_version")!="depth_local_availability_clock.v1" or not isinstance(clock.get("quality_epoch"),int): sys.exit(78)
    c=d.get("continuous")
    if c is not None and (not isinstance(c,dict) or c.get("schema_version")!="continuous_certified_depth.v1"): sys.exit(78)
    sys.exit(0)
except (ValueError,TypeError,KeyError): sys.exit(78)
'
}
readiness=0; research_ready || readiness=$?
if ((readiness == 78)); then incompatible_source; fi
if ((readiness != 1)); then
  printf '[复用] 已有 Liquidity 成交流源 · 不要求盘口 execution-grade\n'
else
  mkdir -p "$(dirname "$UPSTREAM_LOG")"
  TRADING_RUNTIME_ROOT="$RUNTIME_ROOT" BINANCE_REST_GATEWAY_URL="$GATEWAY_URL" \
    BINANCE_REST_CALLER_ID="fixed-joint-liquidity" \
    "$LIQUIDITY_BINARY" liquidity-serve \
    --config "$CONFIG_PATH" --bind "$BIND_ADDR" --interval-ms 500 >"$UPSTREAM_LOG" 2>&1 9>&- &
  LIQUIDITY_PID=$!; LIQUIDITY_OWNED=1
  printf '[启动] Liquidity + Wall V2 最小事实源 · pid=%s\n' "$LIQUIDITY_PID"
fi
waited=0
while true; do
  readiness=0; research_ready || readiness=$?
  if ((readiness == 0 && CONTINUOUS_DEPTH_COLLECTION == 1)); then
    continuous_protocol_compatible || readiness=$?
    if ((readiness == 78)); then
      printf '[失败] 连续半径行情源的能力标记或协议结构不兼容；请重启旧行情源，未替换共享进程\n' >&2
      exit 78
    fi
  fi
  if ((readiness == 0)); then break; fi
  if ((readiness == 78)); then incompatible_source; fi
  if ((LIQUIDITY_OWNED == 1)); then
    process_is_running "$LIQUIDITY_PID" || { tail -n 30 "$UPSTREAM_LOG" >&2 || true; exit 1; }
  fi
  ((waited < STARTUP_TIMEOUT_SEC)) || { printf '[失败] 研究输入预热超时（成交流未就绪或盘口协议端点不可达）\n' >&2; exit 1; }
  if ((waited == 0 || waited % 10 == 0)); then printf '[预热] 等待研究输入 · %ss/%ss\n' "$waited" "$STARTUP_TIMEOUT_SEC"; fi
  sleep 1; waited=$((waited + 1))
done
printf '[就绪] 新版联合 OOS 事实源已就绪\n'

"${collector_command[@]}" --artifact "$ARTIFACT" --output-dir "$OUTPUT_DIR" --liquidity-url "http://${BIND_ADDR}/v1/liquidity/snapshot" 9>&- &
COLLECTOR_PID=$!
status=0; input_paused=0
while process_is_running "$COLLECTOR_PID"; do
  if ((LIQUIDITY_OWNED == 1)) && ! process_is_running "$LIQUIDITY_PID"; then
    printf '[失败] 本次启动的 Liquidity 已退出\n' >&2; status=1; break
  fi
  readiness=0; research_ready || readiness=$?
  if ((readiness == 0)); then
    if ((input_paused == 1)); then
      printf '[恢复] 研究输入重新合格；继续原进程采集\n' >&2
    fi
    input_paused=0
  elif ((readiness == 78)); then
    printf '[失败] 运行中的行情源协议变为不兼容；停止联合 OOS\n' >&2
    status=78
    break
  elif ((input_paused == 0)); then
    printf '[暂停] 研究输入暂时不合格；冻结新样本，等待行情自动重连\n' >&2
    input_paused=1
  fi
  interruptible_sleep 5
done
if ((status != 0)); then exit "$status"; fi
wait "$COLLECTOR_PID"
