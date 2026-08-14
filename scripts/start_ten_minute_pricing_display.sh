#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
source scripts/lib/terminal_ui.sh

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
BIND_ADDR="${BIND_ADDR:-127.0.0.1:8787}"
DISPLAY_INTERVAL_SEC="${DISPLAY_INTERVAL_SEC:-5}"
DISPLAY_HEARTBEAT_SEC="${DISPLAY_HEARTBEAT_SEC:-30}"
RESEARCH_LOG="${RESEARCH_LOG:-logs/all_strategy_research_runtime.log}"
M2_OUTPUT_DIR="${M2_OUTPUT_DIR:-logs/ten_minute_m2_future_oos_v2}"
M2_LIVE_STATE_PATH="${M2_LIVE_STATE_PATH:-${M2_OUTPUT_DIR}/m2_live_shadow_state_v1.json}"
M2_REPORT_PATH="${M2_REPORT_PATH:-${M2_OUTPUT_DIR}/m2_future_oos_report_v2.json}"
M2_DASHBOARD_RENDERER="${M2_DASHBOARD_RENDERER:-scripts/lib/ten_minute_m2_dashboard.py}"
RESEARCH_PID=""
LAST_DISPLAY_SIGNATURE=""
LAST_DISPLAY_KEY=""
LAST_MARKOUT_KEY=""
LAST_DISPLAY_EPOCH=0

usage() {
  cat <<'USAGE'
Usage:
  scripts/start_ten_minute_pricing_display.sh [options]

Options:
  --config PATH       Config file path. Default: config.yaml
  --bind ADDR         Liquidity service bind address. Default: 127.0.0.1:8787
  --interval-sec N    Display refresh interval. Default: 5
  -h, --help          Show this help

The old Alpha, order-book, Polymarket, discovery and frozen-validation
pipelines run in the background. This terminal displays 10-minute pricing and
the three-model real-time research lifecycle (RESEARCH ONLY / NO TRADE).
All background output is written to logs/all_strategy_research_runtime.log.
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --config)
      CONFIG_PATH="${2:?missing value for --config}"
      shift 2
      ;;
    --bind)
      BIND_ADDR="${2:?missing value for --bind}"
      shift 2
      ;;
    --interval-sec)
      DISPLAY_INTERVAL_SEC="${2:?missing value for --interval-sec}"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

config_section_value() {
  local section="$1"
  local key="$2"
  local fallback="$3"
  awk -v section="$section" -v key="$key" -v fallback="$fallback" '
    $1 == section ":" { in_section=1; next }
    in_section && /^[^[:space:]]/ { exit }
    in_section && $1 == key ":" { print $2; found=1; exit }
    END { if (!found) print fallback }
  ' "$CONFIG_PATH"
}

SAMPLE_PATH="${TEN_MINUTE_SAMPLES_PATH:-$(config_section_value ten_minute_pricing samples_path logs/ten_minute_pricing_samples_v4.csv)}"
MARKOUT_PATH="${TEN_MINUTE_MARKOUT_PATH:-$(config_section_value ten_minute_pricing markouts_path logs/ten_minute_pricing_markouts_v4.csv)}"
MODEL_PATH="${TEN_MINUTE_MODEL_PATH:-$(config_section_value ten_minute_candidate_mining fair_model_path logs/ten_minute_fair_model_v3.json)}"
STATE_PATH="${TEN_MINUTE_STATE_PATH:-$(config_section_value ten_minute_candidate_mining state_path logs/ten_minute_candidate_validation_v6.json)}"
VALIDATION_TARGET="${TEN_MINUTE_VALIDATION_TARGET:-$(config_section_value ten_minute_candidate_mining model_validation_min_events 144)}"

if [[ ! "$VALIDATION_TARGET" =~ ^[1-9][0-9]*$ ]]; then
  echo "Invalid ten-minute validation target: $VALIDATION_TARGET" >&2
  exit 2
fi
if [[ ! -f "$M2_DASHBOARD_RENDERER" ]]; then
  echo "Missing M2/M3 dashboard renderer: $M2_DASHBOARD_RENDERER" >&2
  exit 1
fi

is_running() {
  [[ -n "$1" ]] && kill -0 "$1" 2>/dev/null
}

cleanup() {
  local status=$?
  trap - EXIT INT TERM
  if is_running "$RESEARCH_PID"; then
    kill "$RESEARCH_PID" 2>/dev/null || true
  fi
  [[ -z "$RESEARCH_PID" ]] || wait "$RESEARCH_PID" 2>/dev/null || true
  exit "$status"
}

trap cleanup EXIT INT TERM
mkdir -p "$(dirname "$RESEARCH_LOG")"

ui_session_header "TEN-MINUTE PRICING + M2/M3" "三模型实时研究看板 | RESEARCH ONLY | NO TRADE"
ui_panel "10M MODEL" research \
  "Source     $(ui_repo_path "$SAMPLE_PATH")" \
  "Markouts   $(ui_repo_path "$MARKOUT_PATH")" \
  "Model      $(ui_repo_path "$MODEL_PATH")"
ui_panel "3-MODEL SHADOW" research \
  "Models     M2-Z | M2-Z+60s动量 | M3结算距离" \
  "Lifecycle  窗口开始 → 预测出数 → 固定边界结算" \
  "State      $(ui_repo_path "$M2_LIVE_STATE_PATH")"
ui_panel "BACKGROUND" live \
  "Alpha      Live/Paper/Research all evaluated" \
  "Order book 盘口采集、Discovery、Frozen、Poly 继续运行" \
  "Log        $(ui_repo_path "$RESEARCH_LOG")"

VERBOSE=0 CONFIG_PATH="$CONFIG_PATH" BIND_ADDR="$BIND_ADDR" \
  bash scripts/start_all_strategy_research.sh \
    >"$RESEARCH_LOG" 2>&1 &
RESEARCH_PID=$!

ui_status ready "后台旧策略管道已启动 | pid=${RESEARCH_PID}"
ui_status info "当前终端显示 10 分钟定价 + 三模型实时研究看板 | Ctrl-C 停止全部管道"

file_signature() {
  local path
  for path in \
    "$SAMPLE_PATH" "$MARKOUT_PATH" "$MODEL_PATH" "$STATE_PATH" \
    "$M2_LIVE_STATE_PATH" "$M2_REPORT_PATH"; do
    if [[ -f "$path" ]]; then
      stat -f '%m:%z' "$path" 2>/dev/null || printf '0:0\n'
    else
      printf '0:0\n'
    fi
  done | tr '\n' ':'
}

while is_running "$RESEARCH_PID"; do
  now_epoch="$(date +%s)"
  display_signature="$(file_signature)"
  if [[ "$display_signature" != "$LAST_DISPLAY_SIGNATURE" ]] \
    || ((now_epoch - LAST_DISPLAY_EPOCH >= DISPLAY_HEARTBEAT_SEC)); then
    display_output="$(python3 - "$SAMPLE_PATH" "$MARKOUT_PATH" "$MODEL_PATH" "$STATE_PATH" "$RESEARCH_LOG" "$LAST_MARKOUT_KEY" "$VALIDATION_TARGET" <<'PY'
import csv
import json
import sys
from datetime import datetime, timezone
from pathlib import Path

sample_path, markout_path, model_path, state_path, research_log = map(Path, sys.argv[1:6])
last_markout_key = sys.argv[6]
validation_target = int(sys.argv[7])

def latest_csv(path, sort_key):
    if not path.exists():
        return None
    try:
        with path.open(newline="", encoding="utf-8") as handle:
            rows = list(csv.DictReader(handle))
    except (OSError, UnicodeError, csv.Error):
        return None
    rows = [row for row in rows if row.get(sort_key)]
    return max(rows, key=lambda row: row.get(sort_key, "")) if rows else None

def read_json(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {}

def value(row, key, fallback="--"):
    if not row:
        return fallback
    raw = row.get(key, "")
    return raw if raw not in (None, "") else fallback

def age(text):
    try:
        parsed = datetime.fromisoformat(text.replace("Z", "+00:00"))
        return max(0, int(datetime.now(timezone.utc).timestamp() - parsed.timestamp()))
    except (AttributeError, ValueError):
        return None

def number(row, key):
    try:
        return float(row.get(key, ""))
    except (AttributeError, TypeError, ValueError):
        return None

def boolean(row, key):
    try:
        return str(row.get(key, "")).strip().lower() == "true"
    except AttributeError:
        return False

sample = latest_csv(sample_path, "sample_time")
markout = latest_csv(markout_path, "actual_markout_time")
model = read_json(model_path)
state = read_json(state_path)
validation = state.get("model_validation") or {}
validation_samples = validation.get("samples", 0)
if isinstance(validation_samples, dict):
    validation_samples = len(validation_samples)
bins = state.get("bins") or {}
calibration_events = bins.get("calibration_events", "--")
model_schema_ok = model.get("schema_version") == "ten-minute-fair-model.v2"
model_protocol_ok = bool(model) and bool(state) and model.get("protocol_hash") == state.get("protocol_hash")
actionable_sample_minutes = sorted(
    int(minute) for minute in model.get("actionable_sample_minutes", [])
    if str(minute).isdigit()
)
try:
    current_sample_minute = int(value(sample, "sample_id", "").rsplit("-", 1)[-1])
except (TypeError, ValueError):
    current_sample_minute = None
current_phase_actionable = current_sample_minute in actionable_sample_minutes
model_usable_now = (
    model_schema_ok
    and model_protocol_ok
    and model.get("shadow_actionable", False)
    and current_phase_actionable
)

markout_key = ""
if markout:
    markout_key = "|".join(
        [value(markout, "settlement_id", ""), value(markout, "actual_markout_time", "")]
    )
display_key = "|".join(
    [
        value(sample, "sample_time", ""),
        value(model, "model_version", ""),
        str(state.get("updated_at_ms", "")),
        markout_key,
    ]
)
print(f"__DISPLAY_KEY__{display_key}")
print(f"__MARKOUT_KEY__{markout_key}")

now = datetime.now().astimezone().strftime("%H:%M:%S")
sample_age = age(value(sample, "sample_time", ""))
sample_age_text = f"{sample_age}s" if sample_age is not None else "--"
model_status = "缺失"
if model and not model_schema_ok:
    model_status = "拒绝:旧模型"
elif model and not model_protocol_ok:
    model_status = "拒绝:协议不匹配"
elif model and not model.get("shadow_actionable", False):
    model_status = "Shadow验证中"
elif model and not current_phase_actionable:
    model_status = f"M{current_sample_minute}未验证" if current_sample_minute is not None else "节点未知"
elif model:
    model_status = "研究验证通过"

action = "仅研究通过" if model_usable_now else "禁止交易"
print(f"[10M] {now} | 状态={model_status} | 执行={action} | 模型={value(model, 'model_version')} | 最新样本age={sample_age_text}")
print(
    "      "
    f"价格={value(sample, 'current_price')} | 结算线={value(sample, 'strike_price')} | "
    f"原始多={value(sample, 'raw_structural_up_probability')} | "
    f"研究公平多={value(sample, 'fair_up_probability')} | "
    f"多={value(sample, 'up_probability')} | 空={value(sample, 'down_probability')}"
)
print(
    "      "
    f"研究EV多={value(sample, 'up_expectancy_r')}R | "
    f"研究EV空={value(sample, 'down_expectancy_r')}R | "
    f"计算完成={value(sample, 'pricing_ready')} | 训练期校准={value(sample, 'calibrated')} | "
    f"未来验证={value(sample, 'shadow_actionable')} | 盈亏平衡=55.56%"
)
blockers = value(sample, "blockers", "none")
if blockers == "--":
    blockers = "none"
print(f"      blockers={blockers}")

if markout and markout_key != last_markout_key:
    up_probability = number(markout, "up_probability")
    down_probability = number(markout, "down_probability")
    up_ev = number(markout, "up_expectancy_r")
    down_ev = number(markout, "down_expectancy_r")
    outcome = value(markout, "outcome")
    markout_calibrated = boolean(markout, "calibrated")
    markout_shadow_actionable = boolean(markout, "shadow_actionable")
    break_even = 1.0 / 1.8
    model_direction = "NO_TRADE"
    if markout_calibrated and markout_shadow_actionable and outcome in ("WIN", "LOSS", "FLAT"):
        if up_probability is not None and up_ev is not None and up_probability >= break_even and up_ev > 0.0:
            model_direction = "UP"
        elif down_probability is not None and down_ev is not None and down_probability >= break_even and down_ev > 0.0:
            model_direction = "DOWN"

    if model_direction == "NO_TRADE":
        if not markout_calibrated:
            reason = "未校准"
        elif not markout_shadow_actionable:
            reason = "未来验证未通过"
        else:
            reason = "无正期望"
        print(
            "[结算] "
            f"Up结果={outcome} | 研究主向=NO_TRADE | "
            f"研究方向结果=NO_TRADE | 原因={reason} | "
            f"{value(markout, 'actual_markout_time')} | timely={value(markout, 'timely')}"
        )
    else:
        model_won = (model_direction == "UP" and outcome == "WIN") or (
            model_direction == "DOWN" and outcome == "LOSS"
        )
        model_result = "WIN" if model_won else "LOSS"
        model_r = "+0.800000R" if model_won else "-1.000000R"
        print(
            "[结算] "
            f"Up结果={outcome} | 研究主向={model_direction} | "
            f"研究方向结果={model_result} | 研究方向R={model_r} | "
            f"{value(markout, 'actual_markout_time')} | timely={value(markout, 'timely')}"
        )
elif not markout:
    print("[结算] 暂无已结算 10 分钟事件")

phase_summaries = validation.get("phase_summaries") or {}
phase_parts = []
for minute in (0, 3, 5, 8):
    phase = phase_summaries.get(str(minute), phase_summaries.get(minute, {})) or {}
    if not phase:
        continue
    phase_parts.append(
        f"M{minute}:{'PASS' if phase.get('actionable', False) else 'WAIT'} "
        f"n={phase.get('actionable_independent_events', 0)} "
        f"ECE={phase.get('ece', '--')} EV={phase.get('expectancy_r', '--')} "
        f"CI=[{phase.get('bootstrap_ev_ci_low', '--')},{phase.get('bootstrap_ev_ci_high', '--')}]"
    )
print(
    "[验证] "
    f"训练独立事件={calibration_events} | "
    f"未来独立事件={validation.get('independent_events', 0)}/{validation_target} | "
    f"可交易节点={','.join(f'M{minute}' for minute in actionable_sample_minutes) or 'none'} | "
    f"ECE={validation.get('ece', '--')} | "
    f"协议={'OK' if model_protocol_ok else 'BLOCK'}"
)
if phase_parts:
    print("[节点] " + " | ".join(phase_parts))
print(f"[后台] Alpha/盘口/Poly/Discovery=运行中 | 日志={research_log}")
PY
)"
    shadow_output=""
    if ! shadow_output="$(python3 "$M2_DASHBOARD_RENDERER" \
      --state "$M2_LIVE_STATE_PATH" \
      --report "$M2_REPORT_PATH" 2>&1)"; then
      shadow_output="[三模型] 看板渲染失败 · RESEARCH ONLY · NO TRADE"
    fi
    display_output="${display_output}"$'\n'"${shadow_output}"
    current_display_key="$(printf '%s\n' "$display_output" | sed -n '1s/^__DISPLAY_KEY__//p')"
    current_display_key="${current_display_key}|${display_signature}"
    current_markout_key="$(printf '%s\n' "$display_output" | sed -n '2s/^__MARKOUT_KEY__//p')"
    if [[ -n "$current_display_key" && "$current_display_key" != "$LAST_DISPLAY_KEY" ]]; then
      printf '%s\n' "$display_output" | sed '1,2d'
      LAST_DISPLAY_KEY="$current_display_key"
    fi
    LAST_MARKOUT_KEY="$current_markout_key"
    LAST_DISPLAY_SIGNATURE="$display_signature"
    LAST_DISPLAY_EPOCH="$now_epoch"
  fi
  sleep "$DISPLAY_INTERVAL_SEC"
done

wait "$RESEARCH_PID"
