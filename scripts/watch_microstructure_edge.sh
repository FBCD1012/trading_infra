#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."
source scripts/lib/terminal_ui.sh
source scripts/lib/process_tree.sh
ui_logo research

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
RESEARCH_BINARY="${TRADING_RESEARCH_BIN_PATH:-$PWD/target/release/trading_research}"

prepare_research_binary() {
  if [[ -z "${TRADING_RESEARCH_BIN_PATH:-}" ]]; then
    cargo build --release --features research-cli --bin trading_research || return $?
  fi
  if [[ ! -x "$RESEARCH_BINARY" ]]; then
    echo "[edge][error] research binary is not executable: $RESEARCH_BINARY" >&2
    return 1
  fi
  "$RESEARCH_BINARY" --help >/dev/null || return $?
}

config_section_value() {
  local section="$1"
  local key="$2"
  local fallback="$3"
  local configured
  configured="$(awk -v section="$section" -v key="$key" '
    $1 == section ":" { in_section=1; next }
    in_section && /^[^[:space:]]/ { in_section=0 }
    in_section && $1 == key ":" { print $2; exit }
  ' "$CONFIG_PATH" 2>/dev/null || true)"
  printf '%s\n' "${configured:-$fallback}"
}

MARKOUT_CSV="${MARKOUT_CSV:-$(config_section_value alert microstructure_markouts_csv_path logs/microstructure_markouts_v4.csv)}"
ALPHA_MARKOUT_CSV="${ALPHA_MARKOUT_CSV:-$(config_section_value alert alpha_context_markouts_csv_path logs/alpha_context_markouts_v4.csv)}"
configured_alpha_template="$(config_section_value research_outputs alpha_context_edge_report_template artifacts/research_runs/alpha_strategy_test_{timestamp}.json)"
ALPHA_OUTPUT_DIR="${ALPHA_OUTPUT_DIR:-$(dirname "$configured_alpha_template")}"
ALPHA_REPORT_TEMPLATE="${ALPHA_REPORT_TEMPLATE:-${ALPHA_OUTPUT_DIR}/alpha_context_edge_{window_start}_{window_end}.json}"
configured_forward_template="$(config_section_value research_outputs forward_edge_report_template artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json)"
OUTPUT_DIR="${OUTPUT_DIR:-$(dirname "$configured_forward_template")}"
FORWARD_REPORT_TEMPLATE="${FORWARD_REPORT_TEMPLATE:-${OUTPUT_DIR}/$(basename "$configured_forward_template")}"
configured_asof_template="$(config_section_value research_outputs forward_asof_reversal_report_template artifacts/research_runs/microstructure_asof_reversal_{window_start}_{window_end}.json)"
ASOF_OUTPUT_DIR="${ASOF_OUTPUT_DIR:-$(dirname "$configured_asof_template")}"
ASOF_REPORT_TEMPLATE="${ASOF_REPORT_TEMPLATE:-${ASOF_OUTPUT_DIR}/$(basename "$configured_asof_template")}"
ASOF_REPORT_BASENAME="$(basename "$ASOF_REPORT_TEMPLATE")"
ASOF_REPORT_PREFIX="${ASOF_REPORT_BASENAME%%\{window_start\}*}"
if [[ "$ASOF_REPORT_PREFIX" == "$ASOF_REPORT_BASENAME" ]]; then
  ASOF_REPORT_PREFIX="${ASOF_REPORT_BASENAME%%\{window_end\}*}"
fi
ASOF_REPORT_PREFIX="${ASOF_REPORT_PREFIX:-microstructure_asof_reversal_}"
STATE_FILE="${STATE_FILE:-$(config_section_value research_outputs forward_edge_state_path "${OUTPUT_DIR}/microstructure_edge_forward.state")}"
REPORT_QUEUE_DIR="${REPORT_QUEUE_DIR:-${OUTPUT_DIR}/.microstructure_report_queue}"
REPORT_QUEUE_QUEUED_DIR="${REPORT_QUEUE_QUEUED_DIR:-${REPORT_QUEUE_DIR}/queued}"
REPORT_QUEUE_RUNNING_DIR="${REPORT_QUEUE_RUNNING_DIR:-${REPORT_QUEUE_DIR}/running}"
REPORT_QUEUE_COMPLETED_DIR="${REPORT_QUEUE_COMPLETED_DIR:-${REPORT_QUEUE_DIR}/completed}"
REPORT_QUEUE_FAILED_DIR="${REPORT_QUEUE_FAILED_DIR:-${REPORT_QUEUE_DIR}/failed}"
REPORT_WORKER_LOCK_DIR="${REPORT_WORKER_LOCK_DIR:-${REPORT_QUEUE_DIR}/worker.lock}"
ASOF_LOCK_DIR="${ASOF_LOCK_DIR:-${REPORT_QUEUE_DIR}/asof.lock}"
FREEZE_ENABLED="${FREEZE_ENABLED:-$(config_section_value microstructure_freeze enabled false)}"
FREEZE_STATE_PATH="${FREEZE_STATE_PATH:-$(config_section_value microstructure_freeze state_path logs/frozen_microstructure_validation_v3.json)}"
configured_frozen_template="$(config_section_value microstructure_freeze report_template artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json)"
FROZEN_OUTPUT_DIR="${FROZEN_OUTPUT_DIR:-$(dirname "$configured_frozen_template")}"
FROZEN_REPORT_BUDGET_BYTES="${FROZEN_REPORT_BUDGET_BYTES:-268435456}"
FROZEN_REPORT_BASENAME="$(basename "$configured_frozen_template")"
FROZEN_REPORT_PREFIX="${FROZEN_REPORT_BASENAME%%\{timestamp\}*}"
FROZEN_REPORT_PREFIX="${FROZEN_REPORT_PREFIX:-frozen_validation_}"
TEN_MINUTE_CANDIDATE_ENABLED="${TEN_MINUTE_CANDIDATE_ENABLED:-$(config_section_value ten_minute_candidate_mining enabled false)}"
TEN_MINUTE_MARKOUT_CSV="${TEN_MINUTE_MARKOUT_CSV:-$(config_section_value ten_minute_pricing markouts_path logs/ten_minute_pricing_markouts_v4.csv)}"
TEN_MINUTE_CANDIDATE_STATE_PATH="${TEN_MINUTE_CANDIDATE_STATE_PATH:-$(config_section_value ten_minute_candidate_mining state_path logs/ten_minute_candidate_validation_v6.json)}"
configured_candidate_template="$(config_section_value ten_minute_candidate_mining report_template artifacts/research_runs/ten_minute_candidates/ten_minute_candidates_v6_{timestamp}.json)"
TEN_MINUTE_CANDIDATE_OUTPUT_DIR="${TEN_MINUTE_CANDIDATE_OUTPUT_DIR:-$(dirname "$configured_candidate_template")}"
TEN_MINUTE_CANDIDATE_REPORT_BUDGET_BYTES="${TEN_MINUTE_CANDIDATE_REPORT_BUDGET_BYTES:-268435456}"
TEN_MINUTE_CANDIDATE_REPORT_BASENAME="$(basename "$configured_candidate_template")"
TEN_MINUTE_CANDIDATE_REPORT_PREFIX="${TEN_MINUTE_CANDIDATE_REPORT_BASENAME%%\{timestamp\}*}"
TEN_MINUTE_CANDIDATE_REPORT_PREFIX="${TEN_MINUTE_CANDIDATE_REPORT_PREFIX:-ten_minute_candidates_v6_}"
POLY_TWO_LEG_REPORT_ENABLED="${POLY_TWO_LEG_REPORT_ENABLED:-$(config_section_value poly_two_leg_research enabled false)}"
POLY_TWO_LEG_MARKOUT_CSV="${POLY_TWO_LEG_MARKOUT_CSV:-$(config_section_value poly_two_leg_research markouts_path logs/poly_two_leg_markouts_v4.csv)}"
configured_poly_two_leg_template="$(config_section_value research_outputs poly_two_leg_report_template artifacts/research_runs/poly_two_leg_report_{timestamp}.json.gz)"
POLY_TWO_LEG_REPORT_TEMPLATE="${POLY_TWO_LEG_REPORT_TEMPLATE:-$configured_poly_two_leg_template}"
DAILY_REPORT_DIR="${DAILY_REPORT_DIR:-$(config_section_value daily_report artifacts_dir artifacts/daily_reports)}"
RISK_REPORT_DIR="${RISK_REPORT_DIR:-$(config_section_value risk_reporting artifacts_dir artifacts/risk_reports)}"
REPORT_FAILURE_DIR="${REPORT_FAILURE_DIR:-${OUTPUT_DIR}/report_failures}"
REPORT_BASENAME="$(basename "$FORWARD_REPORT_TEMPLATE")"
REPORT_PREFIX="${REPORT_BASENAME%%\{window_start\}*}"
if [[ "$REPORT_PREFIX" == "$REPORT_BASENAME" ]]; then
  REPORT_PREFIX="${REPORT_BASENAME%%\{window_end\}*}"
fi
REPORT_PREFIX="${REPORT_PREFIX:-microstructure_edge_forward_}"
HEALTH_URL="${HEALTH_URL:-http://127.0.0.1:8787/v1/liquidity/health}"
SLOT_HOURS="${SLOT_HOURS:-4}"
OFFSET_MAX_MINUTES="${OFFSET_MAX_MINUTES:-120}"
WINDOW_HOURS="${WINDOW_HOURS:-2}"
SETTLEMENT_DELAY_SEC="${SETTLEMENT_DELAY_SEC:-600}"
HEARTBEAT_SEC="${HEARTBEAT_SEC:-300}"
REPORT_BUDGET_BYTES="${REPORT_BUDGET_BYTES:-2147483648}"
MIN_SAMPLES="${MIN_SAMPLES:-20}"
ALPHA_MIN_SAMPLES="${ALPHA_MIN_SAMPLES:-10}"
ALPHA_CLUSTER_GAP_SEC="${ALPHA_CLUSTER_GAP_SEC:-600}"
ALPHA_TOP="${ALPHA_TOP:-100}"
ALPHA_SELECTED_ONLY="${ALPHA_SELECTED_ONLY:-1}"
ALPHA_EXECUTION_ALLOWED_ONLY="${ALPHA_EXECUTION_ALLOWED_ONLY:-0}"
GENERATION_ID="${GENERATION_ID:-$(date -u '+%Y%m%dT%H%M%SZ')}"
ASOF_MIN_BASELINE_SAMPLES="${ASOF_MIN_BASELINE_SAMPLES:-20}"
ASOF_HISTORY_HOURS="${ASOF_HISTORY_HOURS:-72}"
ASOF_HORIZONS_SEC="${ASOF_HORIZONS_SEC:-30,60,180,600}"
CLUSTER_GAP_SEC="${CLUSTER_GAP_SEC:-15}"
TOP="${TOP:-20}"
RUN_ONCE="${RUN_ONCE:-0}"
DRY_SCHEDULE="${DRY_SCHEDULE:-0}"
REQUIRE_HEALTH="${REQUIRE_HEALTH:-1}"
REPORT_WORKER_POLL_SEC="${REPORT_WORKER_POLL_SEC:-5}"
REPORT_WORKER_EXIT_GRACE_SEC="${REPORT_WORKER_EXIT_GRACE_SEC:-5}"
REPORT_QUEUE_COMPLETED_LIMIT="${REPORT_QUEUE_COMPLETED_LIMIT:-200}"
WINDOW_TRANSITION_GRACE_SEC="${WINDOW_TRANSITION_GRACE_SEC:-5}"

slot_sec=$((SLOT_HOURS * 3600))
window_sec=$((WINDOW_HOURS * 3600))
event_grid_sec=600
offset_grid_minutes=10
schedule_seed=0
slot_start_epoch=0
random_offset_minutes=0
window_start_epoch=0
window_end_epoch=0
window_status="scheduled"
REPORT_WORKER_PID=""
REPORT_WORKER_EXTERNAL="0"

format_epoch() {
  if date -u -r "$1" '+%Y-%m-%dT%H:%M:%SZ' 2>/dev/null; then
    return
  fi
  date -u -d "@$1" '+%Y-%m-%dT%H:%M:%SZ'
}

validate_uint() {
  [[ "$1" =~ ^[0-9]+$ ]]
}

calculate_offset() {
  local slot_index
  local mixed
  local offset_steps
  slot_index=$((slot_start_epoch / slot_sec))
  mixed=$(( (slot_index * 1103515245 + schedule_seed * 12345 + 1013904223) & 2147483647 ))
  offset_steps=$((OFFSET_MAX_MINUTES / offset_grid_minutes))
  random_offset_minutes=$(( (mixed % (offset_steps + 1)) * offset_grid_minutes ))
}

align_to_next_event_grid() {
  local epoch="$1"
  printf '%s\n' "$(( (epoch + event_grid_sec - 1) / event_grid_sec * event_grid_sec ))"
}

schedule_slot() {
  calculate_offset
  window_start_epoch=$((slot_start_epoch + random_offset_minutes * 60))
  window_end_epoch=$((window_start_epoch + window_sec))
  window_status="scheduled"
}

persist_state() {
  local state_tmp
  mkdir -p "$(dirname "$STATE_FILE")"
  state_tmp="${STATE_FILE}.tmp.$$"
  printf '%s,%s,%s,%s,%s,%s\n' \
    "$schedule_seed" \
    "$slot_start_epoch" \
    "$random_offset_minutes" \
    "$window_start_epoch" \
    "$window_end_epoch" \
    "$window_status" > "$state_tmp"
  mv "$state_tmp" "$STATE_FILE"
}

load_or_initialize_state() {
  local now
  mkdir -p "$OUTPUT_DIR"
  if [[ -f "$STATE_FILE" ]]; then
    IFS=',' read -r \
      schedule_seed \
      slot_start_epoch \
      random_offset_minutes \
      window_start_epoch \
      window_end_epoch \
      window_status < "$STATE_FILE"
    if ! validate_uint "$schedule_seed" \
      || ! validate_uint "$slot_start_epoch" \
      || ! validate_uint "$random_offset_minutes" \
      || ! validate_uint "$window_start_epoch" \
      || ! validate_uint "$window_end_epoch" \
      || [[ ! "$window_status" =~ ^(scheduled|collecting|settling)$ ]]; then
      echo "[edge][ERROR] invalid state file: $STATE_FILE" >&2
      exit 1
    fi
    if ((random_offset_minutes % offset_grid_minutes != 0 \
      || window_start_epoch % event_grid_sec != 0 \
      || window_end_epoch % event_grid_sec != 0)); then
      now="$(date +%s)"
      slot_start_epoch="$(align_to_next_event_grid "$now")"
      schedule_slot
      persist_state
      echo "[edge][schedule] migrated legacy state to the 10m event grid"
    fi
    return
  fi

  now="$(date +%s)"
  schedule_seed="${SCHEDULE_SEED:-$now}"
  if ! validate_uint "$schedule_seed"; then
    echo "[edge][ERROR] SCHEDULE_SEED must be an unsigned integer" >&2
    exit 1
  fi
  slot_start_epoch="$(align_to_next_event_grid "$now")"
  schedule_slot
  persist_state
}

advance_to_future_slot() {
  local now
  now="$(date +%s)"
  while true; do
    slot_start_epoch=$((slot_start_epoch + slot_sec))
    schedule_slot
    if ((window_start_epoch > now)); then
      persist_state
      return
    fi
    echo "[edge][skip] missed slot=$(format_epoch "$slot_start_epoch")"
  done
}

advance_after_completed_window() {
  local completed_window_end="$1"
  local now
  local lateness

  now="$(date +%s)"
  slot_start_epoch=$((slot_start_epoch + slot_sec))
  schedule_slot

  if ((window_start_epoch <= now)); then
    lateness=$((now - window_start_epoch))
    if ((window_start_epoch == completed_window_end \
      && lateness <= WINDOW_TRANSITION_GRACE_SEC)); then
      window_status="collecting"
      persist_state
      echo "[edge][collecting] adjacent realtime window started | lateness=${lateness}s"
      return
    fi
    echo "[edge][skip] missed slot=$(format_epoch "$slot_start_epoch")"
    advance_to_future_slot
    return
  fi

  persist_state
}

wait_until() {
  local target_epoch="$1"
  local phase="$2"
  local now
  local remaining
  local sleep_for
  while true; do
    now="$(date +%s)"
    remaining=$((target_epoch - now))
    if ((remaining <= 0)); then
      return
    fi
    sleep_for="$HEARTBEAT_SEC"
    if ((remaining < sleep_for)); then
      sleep_for="$remaining"
    fi
    echo "[edge][$phase] remaining=${remaining}s | target=$(format_epoch "$target_epoch")"
    interruptible_sleep "$sleep_for"
  done
}

collector_ready() {
  if [[ "$REQUIRE_HEALTH" == "0" ]]; then
    return 0
  fi
  curl --silent --show-error --fail --max-time 3 "$HEALTH_URL" >/dev/null
}

print_schedule() {
  echo "[edge][schedule] seed=$schedule_seed | slot=$(format_epoch "$slot_start_epoch") | offset=${random_offset_minutes}m"
  echo "[edge][schedule] window=$(format_epoch "$window_start_epoch") -> $(format_epoch "$window_end_epoch") | settle=${SETTLEMENT_DELAY_SEC}s | status=$window_status"
}

prepare_report_queue() {
  mkdir -p \
    "$REPORT_QUEUE_QUEUED_DIR" \
    "$REPORT_QUEUE_RUNNING_DIR" \
    "$REPORT_QUEUE_COMPLETED_DIR" \
    "$REPORT_QUEUE_FAILED_DIR"
}

report_worker_lock_is_live() {
  local pid_file="${REPORT_WORKER_LOCK_DIR}/pid"
  local pid
  [[ -d "$REPORT_WORKER_LOCK_DIR" && -f "$pid_file" ]] || return 1
  pid="$(cat "$pid_file" 2>/dev/null || true)"
  validate_uint "$pid" || return 1
  kill -0 "$pid" 2>/dev/null
}

clear_stale_report_worker_lock() {
  rm -f "${REPORT_WORKER_LOCK_DIR}/pid"
  rmdir "$REPORT_WORKER_LOCK_DIR" 2>/dev/null || true
}

write_lock_pid() {
  local lock_dir="$1"
  local pid="$2"
  local tmp_path="${lock_dir}/pid.tmp.$$"
  printf '%s\n' "$pid" > "$tmp_path" || return 1
  mv "$tmp_path" "${lock_dir}/pid"
}

asof_lock_is_live() {
  local pid_file="${ASOF_LOCK_DIR}/pid"
  local pid
  [[ -d "$ASOF_LOCK_DIR" && -f "$pid_file" ]] || return 1
  pid="$(cat "$pid_file" 2>/dev/null || true)"
  validate_uint "$pid" || return 1
  kill -0 "$pid" 2>/dev/null
}

clear_stale_asof_lock() {
  rm -f "${ASOF_LOCK_DIR}/pid"
  rmdir "$ASOF_LOCK_DIR" 2>/dev/null || true
}

enqueue_report_job() {
  local ready_at_epoch="$((window_end_epoch + SETTLEMENT_DELAY_SEC))"
  local job_name="${window_start_epoch}_${window_end_epoch}.job"
  local queued_path="${REPORT_QUEUE_QUEUED_DIR}/${job_name}"
  local running_path="${REPORT_QUEUE_RUNNING_DIR}/${job_name}"
  local completed_path="${REPORT_QUEUE_COMPLETED_DIR}/${job_name}"
  local failed_path="${REPORT_QUEUE_FAILED_DIR}/${job_name}"
  local tmp_path="${queued_path}.tmp.$$"

  prepare_report_queue || return 1
  if [[ -f "$queued_path" || -f "$running_path" || -f "$completed_path" || -f "$failed_path" ]]; then
    echo "[edge][queue] already recorded ${job_name}"
    return 0
  fi

  printf '%s,%s,%s,%s,%s,%s\n' \
    "$schedule_seed" \
    "$slot_start_epoch" \
    "$random_offset_minutes" \
    "$window_start_epoch" \
    "$window_end_epoch" \
    "$ready_at_epoch" > "$tmp_path" || return 1
  mv "$tmp_path" "$queued_path" || return 1
  echo "[edge][queue] queued ${job_name} | ready=$(format_epoch "$ready_at_epoch")"
}

recover_orphaned_report_jobs() {
  local running_path
  local queued_path
  prepare_report_queue || return 1
  for running_path in "$REPORT_QUEUE_RUNNING_DIR"/*.job; do
    [[ -f "$running_path" ]] || continue
    queued_path="${REPORT_QUEUE_QUEUED_DIR}/$(basename "$running_path")"
    if [[ -f "$queued_path" ]]; then
      mv "$running_path" "${REPORT_QUEUE_FAILED_DIR}/$(basename "$running_path").duplicate"
      continue
    fi
    mv "$running_path" "$queued_path"
    echo "[edge][queue] recovered $(basename "$running_path")"
  done
}

claim_due_report_job() {
  local queued_path
  local running_path
  local ignored_seed
  local ignored_slot
  local ignored_offset
  local ignored_start
  local ignored_end
  local ready_at_epoch
  local now

  now="$(date +%s)"
  for queued_path in "$REPORT_QUEUE_QUEUED_DIR"/*.job; do
    [[ -f "$queued_path" ]] || continue
    IFS=',' read -r \
      ignored_seed \
      ignored_slot \
      ignored_offset \
      ignored_start \
      ignored_end \
      ready_at_epoch < "$queued_path"
    validate_uint "$ready_at_epoch" || continue
    if ((ready_at_epoch > now)); then
      continue
    fi
    running_path="${REPORT_QUEUE_RUNNING_DIR}/$(basename "$queued_path")"
    if mv "$queued_path" "$running_path"; then
      printf '%s\n' "$running_path"
      return 0
    fi
  done
  return 1
}

prune_completed_report_jobs() {
  local completed_count
  local oldest
  while true; do
    completed_count="$(find "$REPORT_QUEUE_COMPLETED_DIR" -maxdepth 1 -type f -name '*.job' | wc -l | tr -d ' ')"
    if ((completed_count <= REPORT_QUEUE_COMPLETED_LIMIT)); then
      return
    fi
    oldest="$(find "$REPORT_QUEUE_COMPLETED_DIR" -maxdepth 1 -type f -name '*.job' -print | sort | head -n 1)"
    [[ -n "$oldest" ]] || return
    rm -f "$oldest"
  done
}

prune_compressed_reports() {
  local total_bytes
  local oldest
  while true; do
    total_bytes="$(find "$OUTPUT_DIR" -maxdepth 1 -type f -name "${REPORT_PREFIX}*.json.gz" -exec stat -f '%z' {} \; | awk '{sum += $1} END {print sum + 0}')"
    if ((total_bytes <= REPORT_BUDGET_BYTES)); then
      return
    fi
    oldest="$(find "$OUTPUT_DIR" -maxdepth 1 -type f -name "${REPORT_PREFIX}*.json.gz" -print | sort | head -n 1)"
    if [[ -z "$oldest" ]]; then
      return
    fi
    rm -f -- "$oldest"
    echo "[edge][storage] pruned $oldest | budget=${REPORT_BUDGET_BYTES}B"
  done
}

prune_asof_reports() {
  local total_bytes
  local oldest
  while true; do
    total_bytes="$(find "$ASOF_OUTPUT_DIR" -maxdepth 1 -type f -name "${ASOF_REPORT_PREFIX}*.json.gz" -exec stat -f '%z' {} \; | awk '{sum += $1} END {print sum + 0}')"
    if ((total_bytes <= REPORT_BUDGET_BYTES)); then
      return
    fi
    oldest="$(find "$ASOF_OUTPUT_DIR" -maxdepth 1 -type f -name "${ASOF_REPORT_PREFIX}*.json.gz" -print | sort | head -n 1)"
    [[ -n "$oldest" ]] || return
    rm -f "$oldest"
    echo "[asof-reversal][storage] pruned $oldest | budget=${REPORT_BUDGET_BYTES}B"
  done
}

prune_frozen_reports() {
  local total_bytes
  local oldest
  while true; do
    total_bytes="$(find "$FROZEN_OUTPUT_DIR" -maxdepth 1 -type f -name "${FROZEN_REPORT_PREFIX}*.json.gz" -exec stat -f '%z' {} \; | awk '{sum += $1} END {print sum + 0}')"
    if ((total_bytes <= FROZEN_REPORT_BUDGET_BYTES)); then
      return
    fi
    oldest="$(find "$FROZEN_OUTPUT_DIR" -maxdepth 1 -type f -name "${FROZEN_REPORT_PREFIX}*.json.gz" -print | sort | head -n 1)"
    if [[ -z "$oldest" ]]; then
      return
    fi
    rm -f -- "$oldest"
    echo "[freeze][storage] pruned $oldest | budget=${FROZEN_REPORT_BUDGET_BYTES}B"
  done
}

prune_ten_minute_candidate_reports() {
  local total_bytes
  local oldest
  while true; do
    total_bytes="$(find "$TEN_MINUTE_CANDIDATE_OUTPUT_DIR" -maxdepth 1 -type f -name "${TEN_MINUTE_CANDIDATE_REPORT_PREFIX}*.json.gz" -exec stat -f '%z' {} \; | awk '{sum += $1} END {print sum + 0}')"
    if ((total_bytes <= TEN_MINUTE_CANDIDATE_REPORT_BUDGET_BYTES)); then
      return
    fi
    oldest="$(find "$TEN_MINUTE_CANDIDATE_OUTPUT_DIR" -maxdepth 1 -type f -name "${TEN_MINUTE_CANDIDATE_REPORT_PREFIX}*.json.gz" -print | sort | head -n 1)"
    if [[ -z "$oldest" ]]; then
      return
    fi
    rm -f -- "$oldest"
    echo "[tmp-candidate][storage] pruned $oldest | budget=${TEN_MINUTE_CANDIDATE_REPORT_BUDGET_BYTES}B"
  done
}

write_ten_minute_candidate_report() {
  local candidate_output_json="$1"
  local finalized_at_epoch="$2"
  mkdir -p "$TEN_MINUTE_CANDIDATE_OUTPUT_DIR" || return 1
  "$RESEARCH_BINARY" ten-minute-candidate-update \
    --config "$CONFIG_PATH" \
    --path "$TEN_MINUTE_MARKOUT_CSV" \
    --window-id "${window_start_epoch}_${window_end_epoch}" \
    --window-start-ms "$((window_start_epoch * 1000))" \
    --window-end-ms "$((window_end_epoch * 1000))" \
    --finalized-at-ms "$((finalized_at_epoch * 1000))" \
    --state-path "$TEN_MINUTE_CANDIDATE_STATE_PATH" \
    --output-json "$candidate_output_json" || return 1
  gzip -f "$candidate_output_json" || return 1
  prune_ten_minute_candidate_reports || return 1
}

write_alpha_context_edge_report() {
  local output_json="$1"
  local finalized_at_epoch="$2"
  local staged_output="${output_json}.staged.$$"
  local args=(
    --config "$CONFIG_PATH"
    --path "$ALPHA_MARKOUT_CSV"
    --cluster-gap-sec "$ALPHA_CLUSTER_GAP_SEC"
    --min-samples "$ALPHA_MIN_SAMPLES"
    --top "$ALPHA_TOP"
    --window-start-ms "$((window_start_epoch * 1000))"
    --window-end-ms "$((window_end_epoch * 1000))"
    --generation-id "$GENERATION_ID"
    --finalized-at-ms "$((finalized_at_epoch * 1000))"
    --skip-empty-output
    --output-json "$staged_output"
  )

  if [[ "$ALPHA_SELECTED_ONLY" == "1" ]]; then
    args+=(--selected-only)
  fi
  if [[ "$ALPHA_EXECUTION_ALLOWED_ONLY" == "1" ]]; then
    args+=(--execution-allowed-only)
  fi

  mkdir -p "$ALPHA_OUTPUT_DIR" || return 1
  rm -f -- "$staged_output" "${staged_output}.gz"
  if ! "$RESEARCH_BINARY" alpha-context-edge "${args[@]}"; then
    rm -f -- "$staged_output" "${staged_output}.gz"
    return 1
  fi
  if [[ ! -f "$staged_output" ]]; then
    echo "[alpha-edge][empty] no eligible groups | window=${window_start_epoch}_${window_end_epoch}"
    return 0
  fi
  if ! gzip -f "$staged_output"; then
    rm -f -- "$staged_output" "${staged_output}.gz"
    return 1
  fi
  if ! mv "${staged_output}.gz" "${output_json}.gz"; then
    rm -f -- "${staged_output}.gz"
    return 1
  fi
}

write_microstructure_edge_report() {
  local output_json="$1"
  local finalized_at_epoch="$2"
  mkdir -p "$OUTPUT_DIR" || return 1
  "$RESEARCH_BINARY" microstructure-edge \
    --config "$CONFIG_PATH" \
    --path "$MARKOUT_CSV" \
    --min-samples "$MIN_SAMPLES" \
    --cluster-gap-sec "$CLUSTER_GAP_SEC" \
    --top "$TOP" \
    --schedule-seed "$schedule_seed" \
    --slot-start-ms "$((slot_start_epoch * 1000))" \
    --random-offset-minutes "$random_offset_minutes" \
    --window-start-ms "$((window_start_epoch * 1000))" \
    --window-end-ms "$((window_end_epoch * 1000))" \
    --settlement-delay-sec "$SETTLEMENT_DELAY_SEC" \
    --finalized-at-ms "$((finalized_at_epoch * 1000))" \
    --output-json "$output_json" || return 1
  gzip -f "$output_json" || return 1
  prune_compressed_reports || return 1
}

write_microstructure_asof_reversal_report() {
  local output_json="$1"
  mkdir -p "$ASOF_OUTPUT_DIR" || return 1
  "$RESEARCH_BINARY" microstructure-asof-reversal \
    --config "$CONFIG_PATH" \
    --path "$MARKOUT_CSV" \
    --horizons-sec "$ASOF_HORIZONS_SEC" \
    --min-samples "$MIN_SAMPLES" \
    --min-baseline-samples "$ASOF_MIN_BASELINE_SAMPLES" \
    --cluster-gap-sec "$CLUSTER_GAP_SEC" \
    --history-hours "$ASOF_HISTORY_HOURS" \
    --window-start-ms "$((window_start_epoch * 1000))" \
    --window-end-ms "$((window_end_epoch * 1000))" \
    --max-markout-lag-ms 5000 \
    --output-json "$output_json" || return 1
  gzip -f "$output_json" || return 1
  prune_asof_reports || return 1
}

write_frozen_validation_report() {
  local frozen_output_json="$1"
  local finalized_at_epoch="$2"
  mkdir -p "$FROZEN_OUTPUT_DIR" || return 1
  "$RESEARCH_BINARY" microstructure-freeze-update \
    --config "$CONFIG_PATH" \
    --path "$MARKOUT_CSV" \
    --window-id "${window_start_epoch}_${window_end_epoch}" \
    --window-start-ms "$((window_start_epoch * 1000))" \
    --window-end-ms "$((window_end_epoch * 1000))" \
    --settlement-delay-sec "$SETTLEMENT_DELAY_SEC" \
    --finalized-at-ms "$((finalized_at_epoch * 1000))" \
    --cluster-gap-sec "$CLUSTER_GAP_SEC" \
    --state-path "$FREEZE_STATE_PATH" \
    --output-json "$frozen_output_json" || return 1
  gzip -f "$frozen_output_json" || return 1
  prune_frozen_reports || return 1
}

write_poly_two_leg_report() {
  local poly_output_json="$1"
  mkdir -p "$(dirname "$poly_output_json")" || return 1
  "$RESEARCH_BINARY" poly-two-leg-report \
    --config "$CONFIG_PATH" \
    --path "$POLY_TWO_LEG_MARKOUT_CSV" \
    --train-fraction 0.7 \
    --ece-bins 10 \
    --bootstrap-iterations 2000 \
    --output-json "$poly_output_json" || return 1
}

report_failure_path() {
  local stage="$1"
  printf '%s/%s_%s_%s.error\n' \
    "$REPORT_FAILURE_DIR" "$window_start_epoch" "$window_end_epoch" "$stage"
}

record_report_failure() {
  local stage="$1"
  local exit_status
  local stderr_path
  local reason=""
  if (($# >= 3)); then
    exit_status="$2"
    stderr_path="$3"
    shift 3
  else
    exit_status="unknown"
    stderr_path=""
    reason="${2:-report failed}"
    shift "$#"
  fi
  mkdir -p "$REPORT_FAILURE_DIR" || return 0
  local failure_path
  failure_path="$(report_failure_path "$stage")"
  {
    printf 'failed_at=%s\n' "$(date -u '+%Y-%m-%dT%H:%M:%SZ')"
    printf 'stage=%s\n' "$stage"
    printf 'window_start=%s\nwindow_end=%s\n' "$window_start_epoch" "$window_end_epoch"
    printf 'exit_status=%s\n' "$exit_status"
    if [[ -n "$reason" ]]; then
      printf 'reason=%s\n' "$reason"
    fi
    if (($# > 0)); then
      printf 'command='
      printf '%q ' "$@"
      printf '\n'
    fi
    printf 'stderr:\n'
    if [[ -f "$stderr_path" ]]; then
      sed -n '1,200p' "$stderr_path"
    fi
  } >"$failure_path" || true
  echo "[report][failure] stage=${stage} exit=${exit_status} file=${failure_path}" >&2
}

run_runtime_report() {
  local stage="$1"
  shift
  local failure_path
  local stderr_path
  local status
  mkdir -p "$REPORT_FAILURE_DIR" || return 1
  failure_path="$(report_failure_path "$stage")"
  stderr_path="${REPORT_FAILURE_DIR}/.${window_start_epoch}_${window_end_epoch}_${stage}.$$.stderr"
  if "$@" 2>"$stderr_path"; then
    rm -f "$failure_path" "$stderr_path"
    return 0
  else
    status=$?
  fi
  record_report_failure "$stage" "$status" "$stderr_path" "$@"
  rm -f "$stderr_path"
  return "$status"
}

write_runtime_reports() {
  local daily_status=0
  local risk_status=0
  local daily_output
  local risk_output
  mkdir -p "$DAILY_REPORT_DIR" "$RISK_REPORT_DIR" || return 1
  daily_output="${DAILY_REPORT_DIR}/${window_start_epoch}_${window_end_epoch}.json"
  risk_output="${RISK_REPORT_DIR}/${window_start_epoch}_${window_end_epoch}.txt"
  run_runtime_report "daily-report" \
    "$RESEARCH_BINARY" daily-report --config "$CONFIG_PATH" --output "$daily_output" \
    || daily_status=$?
  run_runtime_report "risk-report" \
    "$RESEARCH_BINARY" risk-report --config "$CONFIG_PATH" --output "$risk_output" \
    || risk_status=$?
  ((daily_status == 0 && risk_status == 0))
}

update_cross_market_fusion_state() {
  local governance_output_json="$1"
  local finalized_at_epoch="$2"
  "$RESEARCH_BINARY" cross-market-fusion-update \
    --config "$CONFIG_PATH" \
    --path "$POLY_TWO_LEG_MARKOUT_CSV" \
    --dataset auto \
    --window-id "${window_start_epoch}_${window_end_epoch}" \
    --window-start-ms "$((window_start_epoch * 1000))" \
    --window-end-ms "$((window_end_epoch * 1000))" \
    --finalized-at-ms "$((finalized_at_epoch * 1000))" \
    --output-json "$governance_output_json" || return 1
}

launch_asof_report_if_idle() {
  local asof_output_json="$1"
  local asof_pid

  if asof_lock_is_live; then
    echo "[asof-reversal][busy] asof report already running; skipped | window=${window_start_epoch}_${window_end_epoch}"
    return 0
  fi
  clear_stale_asof_lock
  if ! mkdir "$ASOF_LOCK_DIR" 2>/dev/null; then
    echo "[asof-reversal][busy] asof report already running; skipped | window=${window_start_epoch}_${window_end_epoch}"
    return 0
  fi
  if ! write_lock_pid "$ASOF_LOCK_DIR" "$$"; then
    clear_stale_asof_lock
    return 1
  fi

  (
    trap 'rm -f "${ASOF_LOCK_DIR}/pid"; rmdir "$ASOF_LOCK_DIR" 2>/dev/null || true' EXIT
    if write_microstructure_asof_reversal_report "$asof_output_json"; then
      echo "[asof-reversal][done] wrote ${asof_output_json}.gz"
    else
      echo "[asof-reversal][warn] report/storage failure; core governance unchanged" >&2
    fi
  ) &
  asof_pid=$!
  if ! write_lock_pid "$ASOF_LOCK_DIR" "$asof_pid"; then
    kill "$asof_pid" 2>/dev/null || true
    clear_stale_asof_lock
    return 1
  fi
  echo "[asof-reversal][started] pid=${asof_pid} | window=${window_start_epoch}_${window_end_epoch}"
}

run_report_job() {
  local job_path="$1"
  local ready_at_epoch
  local finalized_at_epoch
  local output_json
  local alpha_output_json
  local asof_output_json
  local frozen_output_json
  local candidate_output_json
  local poly_output_json
  local poly_timestamp
  local governance_output_json
  local core_failed=0

  IFS=',' read -r \
    schedule_seed \
    slot_start_epoch \
    random_offset_minutes \
    window_start_epoch \
    window_end_epoch \
    ready_at_epoch < "$job_path"
  if ! validate_uint "$schedule_seed" \
    || ! validate_uint "$slot_start_epoch" \
    || ! validate_uint "$random_offset_minutes" \
    || ! validate_uint "$window_start_epoch" \
    || ! validate_uint "$window_end_epoch" \
    || ! validate_uint "$ready_at_epoch"; then
    echo "[edge][queue] invalid report job: $job_path" >&2
    return 1
  fi

  if ! collector_ready; then
    echo "[edge][queue] collector unavailable at finalization: $HEALTH_URL" >&2
    return 1
  fi

  finalized_at_epoch="$(date +%s)"
  output_json="${FORWARD_REPORT_TEMPLATE//\{window_start\}/$window_start_epoch}"
  output_json="${output_json//\{window_end\}/$window_end_epoch}"

  if write_microstructure_edge_report "$output_json" "$finalized_at_epoch"; then
    echo "[edge][done] wrote ${output_json}.gz"
  else
    echo "[edge][warn] report/storage failure; watcher continues" >&2
    record_report_failure "microstructure-edge" "report_or_storage_failure"
    core_failed=1
  fi

  alpha_output_json="${ALPHA_REPORT_TEMPLATE//\{window_start\}/$window_start_epoch}"
  alpha_output_json="${alpha_output_json//\{window_end\}/$window_end_epoch}"
  if write_alpha_context_edge_report "$alpha_output_json" "$finalized_at_epoch"; then
    if [[ -f "${alpha_output_json}.gz" ]]; then
      echo "[alpha-edge][done] wrote ${alpha_output_json}.gz"
    fi
  else
    echo "[alpha-edge][warn] report/storage failure; watcher continues" >&2
    record_report_failure "alpha-context-edge" "report_or_storage_failure"
    core_failed=1
  fi

  if [[ "$TEN_MINUTE_CANDIDATE_ENABLED" == "true" || "$TEN_MINUTE_CANDIDATE_ENABLED" == "1" ]]; then
    candidate_output_json="${TEN_MINUTE_CANDIDATE_OUTPUT_DIR}/${TEN_MINUTE_CANDIDATE_REPORT_PREFIX}${window_start_epoch}_${window_end_epoch}.json"
    if write_ten_minute_candidate_report "$candidate_output_json" "$finalized_at_epoch"; then
      echo "[tmp-candidate][done] wrote ${candidate_output_json}.gz | Paper/Live=unchanged"
    else
      echo "[tmp-candidate][warn] candidate mining/report/storage failure; discovery watcher continues" >&2
      record_report_failure "ten-minute-candidate" "report_or_storage_failure"
      core_failed=1
    fi
  fi

  if [[ "$FREEZE_ENABLED" == "true" || "$FREEZE_ENABLED" == "1" ]]; then
    frozen_output_json="${FROZEN_OUTPUT_DIR}/${FROZEN_REPORT_PREFIX}${window_start_epoch}_${window_end_epoch}.json"
    if write_frozen_validation_report "$frozen_output_json" "$finalized_at_epoch"; then
      echo "[freeze][done] wrote ${frozen_output_json}.gz | Paper/Live=unchanged"
    else
      echo "[freeze][warn] validation/report/storage failure; discovery watcher continues" >&2
      record_report_failure "microstructure-freeze" "report_or_storage_failure"
      core_failed=1
    fi
  fi

  if [[ "$POLY_TWO_LEG_REPORT_ENABLED" == "true" || "$POLY_TWO_LEG_REPORT_ENABLED" == "1" ]]; then
    poly_timestamp="$(date -u '+%Y%m%dT%H%M%SZ')"
    poly_output_json="${POLY_TWO_LEG_REPORT_TEMPLATE//\{timestamp\}/$poly_timestamp}"
    if write_poly_two_leg_report "$poly_output_json"; then
      echo "[poly-two-leg][done] wrote ${poly_output_json} | Paper/Live=unchanged"
    else
      echo "[poly-two-leg][warn] report/storage failure; discovery watcher continues" >&2
      record_report_failure "poly-two-leg" "report_or_storage_failure"
      core_failed=1
    fi
    governance_output_json="${poly_output_json%.json.gz}_governance.json"
    if update_cross_market_fusion_state "$governance_output_json" "$finalized_at_epoch"; then
      gzip -f "$governance_output_json" || true
      echo "[poly-two-leg][governance] updated | Paper/Live=unchanged"
    else
      echo "[poly-two-leg][warn] governance update failed; discovery watcher continues" >&2
      record_report_failure "cross-market-fusion" "governance_update_failure"
      core_failed=1
    fi
  fi

  if ! write_runtime_reports; then
    echo "[ops-report][warn] daily/risk report generation failed; core research continues" >&2
  fi

  asof_output_json="${ASOF_REPORT_TEMPLATE//\{window_start\}/$window_start_epoch}"
  asof_output_json="${asof_output_json//\{window_end\}/$window_end_epoch}"
  launch_asof_report_if_idle "$asof_output_json" || true
  return "$core_failed"
}

report_worker_cleanup() {
  clear_stale_report_worker_lock
}

report_worker_loop() {
  local job_path
  local destination

  trap report_worker_cleanup EXIT
  trap 'exit 0' INT TERM
  recover_orphaned_report_jobs
  while true; do
    job_path="$(claim_due_report_job || true)"
    if [[ -z "$job_path" ]]; then
      sleep "$REPORT_WORKER_POLL_SEC"
      continue
    fi

    echo "[edge][queue] finalizing $(basename "$job_path")"
    if run_report_job "$job_path"; then
      destination="${REPORT_QUEUE_COMPLETED_DIR}/$(basename "$job_path")"
      mv "$job_path" "$destination"
      prune_completed_report_jobs
      echo "[edge][queue] completed $(basename "$destination")"
    else
      destination="${REPORT_QUEUE_FAILED_DIR}/$(basename "$job_path")"
      mv "$job_path" "$destination"
      echo "[edge][queue][warn] failed $(basename "$destination"); scheduler continues" >&2
    fi
  done
}

start_report_worker() {
  prepare_report_queue || return 1
  if report_worker_lock_is_live; then
    REPORT_WORKER_EXTERNAL="1"
    return 0
  fi
  clear_stale_report_worker_lock
  if ! mkdir "$REPORT_WORKER_LOCK_DIR" 2>/dev/null; then
    if report_worker_lock_is_live; then
      REPORT_WORKER_EXTERNAL="1"
      return 0
    fi
    echo "[edge][queue] unable to acquire report worker lock" >&2
    return 1
  fi
  if ! write_lock_pid "$REPORT_WORKER_LOCK_DIR" "$$"; then
    clear_stale_report_worker_lock
    return 1
  fi

  report_worker_loop &
  REPORT_WORKER_PID=$!
  if ! write_lock_pid "$REPORT_WORKER_LOCK_DIR" "$REPORT_WORKER_PID"; then
    kill "$REPORT_WORKER_PID" 2>/dev/null || true
    clear_stale_report_worker_lock
    return 1
  fi
  REPORT_WORKER_EXTERNAL="0"
  echo "[edge][queue] report worker started | pid=${REPORT_WORKER_PID}"
}

ensure_report_worker() {
  if [[ -n "$REPORT_WORKER_PID" ]] && kill -0 "$REPORT_WORKER_PID" 2>/dev/null; then
    return 0
  fi
  if report_worker_lock_is_live; then
    REPORT_WORKER_EXTERNAL="1"
    return 0
  fi
  REPORT_WORKER_PID=""
  start_report_worker
}

stop_local_report_worker() {
  if [[ "$REPORT_WORKER_EXTERNAL" == "0" \
    && -n "$REPORT_WORKER_PID" ]] \
    && kill -0 "$REPORT_WORKER_PID" 2>/dev/null; then
    request_process_stop "$REPORT_WORKER_PID"
    if ! wait_for_processes_stop "$REPORT_WORKER_EXIT_GRACE_SEC" "$REPORT_WORKER_PID"; then
      stop_process_tree "$REPORT_WORKER_PID" "$REPORT_WORKER_EXIT_GRACE_SEC"
    fi
    force_and_reap_process "$REPORT_WORKER_PID" "研究报告 worker"
  fi
  REPORT_WORKER_PID=""
}

watcher_cleanup() {
  local status=$?
  trap - EXIT INT TERM
  stop_local_report_worker
  exit "$status"
}

if [[ "${WATCHER_LIBRARY_ONLY:-0}" == "1" ]]; then
  if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then
    return 0
  fi
  exit 0
fi

if [[ "$DRY_SCHEDULE" != "1" ]]; then
  prepare_research_binary
fi

load_or_initialize_state
print_schedule

if [[ "$DRY_SCHEDULE" == "1" ]]; then
  exit 0
fi

start_report_worker
trap watcher_cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

while true; do
  ensure_report_worker || echo "[edge][queue][warn] report worker unavailable; queued jobs retained" >&2
  now="$(date +%s)"
  if [[ "$window_status" == "scheduled" ]] && ((now > window_start_epoch)); then
    echo "[edge][skip] monitor missed the predeclared start; no historical backfill"
    advance_to_future_slot
    print_schedule
    continue
  fi

  if [[ "$window_status" == "scheduled" ]]; then
    wait_until "$window_start_epoch" "waiting"
    if ! collector_ready; then
      ui_logo degraded
      echo "[edge][skip] collector unavailable at scheduled start: $HEALTH_URL" >&2
      advance_to_future_slot
      print_schedule
      continue
    fi
    window_status="collecting"
    persist_state
    echo "[edge][collecting] realtime window started"
  fi

  wait_until "$window_end_epoch" "collecting"
  completed_window_end="$window_end_epoch"
  if ! enqueue_report_job; then
    echo "[edge][queue][warn] unable to persist finalization job; retrying" >&2
    sleep "$REPORT_WORKER_POLL_SEC"
    continue
  fi

  if [[ "$RUN_ONCE" == "1" ]]; then
    exit 0
  fi

  advance_after_completed_window "$completed_window_end"
  print_schedule
done
