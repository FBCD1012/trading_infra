#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."
source scripts/lib/terminal_ui.sh
ui_logo research

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"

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

MARKOUT_CSV="${MARKOUT_CSV:-$(config_section_value alert microstructure_markouts_csv_path logs/microstructure_markouts_v3.csv)}"
configured_forward_template="$(config_section_value research_outputs forward_edge_report_template artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json)"
OUTPUT_DIR="${OUTPUT_DIR:-$(dirname "$configured_forward_template")}"
FORWARD_REPORT_TEMPLATE="${FORWARD_REPORT_TEMPLATE:-${OUTPUT_DIR}/$(basename "$configured_forward_template")}"
STATE_FILE="${STATE_FILE:-$(config_section_value research_outputs forward_edge_state_path "${OUTPUT_DIR}/microstructure_edge_forward.state")}"
FREEZE_ENABLED="${FREEZE_ENABLED:-$(config_section_value microstructure_freeze enabled false)}"
FREEZE_STATE_PATH="${FREEZE_STATE_PATH:-$(config_section_value microstructure_freeze state_path logs/frozen_microstructure_validation_v3.json)}"
configured_frozen_template="$(config_section_value microstructure_freeze report_template artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json)"
FROZEN_OUTPUT_DIR="${FROZEN_OUTPUT_DIR:-$(dirname "$configured_frozen_template")}"
FROZEN_REPORT_BUDGET_BYTES="${FROZEN_REPORT_BUDGET_BYTES:-268435456}"
FROZEN_REPORT_BASENAME="$(basename "$configured_frozen_template")"
FROZEN_REPORT_PREFIX="${FROZEN_REPORT_BASENAME%%\{timestamp\}*}"
FROZEN_REPORT_PREFIX="${FROZEN_REPORT_PREFIX:-frozen_validation_}"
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
HORIZON_SEC="${HORIZON_SEC:-600}"
PAYOUT_R="${PAYOUT_R:-0.8}"
MIN_SAMPLES="${MIN_SAMPLES:-20}"
CLUSTER_GAP_SEC="${CLUSTER_GAP_SEC:-15}"
TOP="${TOP:-20}"
RUN_ONCE="${RUN_ONCE:-0}"
DRY_SCHEDULE="${DRY_SCHEDULE:-0}"
REQUIRE_HEALTH="${REQUIRE_HEALTH:-1}"

slot_sec=$((SLOT_HOURS * 3600))
window_sec=$((WINDOW_HOURS * 3600))
schedule_seed=0
slot_start_epoch=0
random_offset_minutes=0
window_start_epoch=0
window_end_epoch=0
window_status="scheduled"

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
  slot_index=$((slot_start_epoch / slot_sec))
  mixed=$(( (slot_index * 1103515245 + schedule_seed * 12345 + 1013904223) & 2147483647 ))
  random_offset_minutes=$((mixed % (OFFSET_MAX_MINUTES + 1)))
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
    return
  fi

  now="$(date +%s)"
  schedule_seed="${SCHEDULE_SEED:-$now}"
  if ! validate_uint "$schedule_seed"; then
    echo "[edge][ERROR] SCHEDULE_SEED must be an unsigned integer" >&2
    exit 1
  fi
  slot_start_epoch="$now"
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
    sleep "$sleep_for"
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

run_report() {
  local finalized_at_epoch
  local output_json
  local frozen_output_json
  finalized_at_epoch="$(date +%s)"
  output_json="${FORWARD_REPORT_TEMPLATE//\{window_start\}/$window_start_epoch}"
  output_json="${output_json//\{window_end\}/$window_end_epoch}"

  cargo run --quiet -- microstructure-edge \
    --config "$CONFIG_PATH" \
    --path "$MARKOUT_CSV" \
    --horizon-sec "$HORIZON_SEC" \
    --payout-r "$PAYOUT_R" \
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
    --output-json "$output_json"
  gzip -f "$output_json"
  prune_compressed_reports
  echo "[edge][done] wrote ${output_json}.gz"

  if [[ "$FREEZE_ENABLED" == "true" || "$FREEZE_ENABLED" == "1" ]]; then
    mkdir -p "$FROZEN_OUTPUT_DIR"
    frozen_output_json="${FROZEN_OUTPUT_DIR}/${FROZEN_REPORT_PREFIX}${window_start_epoch}_${window_end_epoch}.json"
    if cargo run --quiet -- microstructure-freeze-update \
      --config "$CONFIG_PATH" \
      --path "$MARKOUT_CSV" \
      --window-id "${window_start_epoch}_${window_end_epoch}" \
      --window-start-ms "$((window_start_epoch * 1000))" \
      --window-end-ms "$((window_end_epoch * 1000))" \
      --settlement-delay-sec "$SETTLEMENT_DELAY_SEC" \
      --finalized-at-ms "$((finalized_at_epoch * 1000))" \
      --cluster-gap-sec "$CLUSTER_GAP_SEC" \
      --state-path "$FREEZE_STATE_PATH" \
      --output-json "$frozen_output_json"; then
      if gzip -f "$frozen_output_json"; then
        prune_frozen_reports
        echo "[freeze][done] wrote ${frozen_output_json}.gz | Paper/Live=unchanged"
      else
        echo "[freeze][warn] report compression failed; discovery watcher continues" >&2
      fi
    else
      echo "[freeze][warn] validation update failed; discovery watcher continues" >&2
    fi
  fi
}

load_or_initialize_state
print_schedule

if [[ "$DRY_SCHEDULE" == "1" ]]; then
  exit 0
fi

while true; do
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
  window_status="settling"
  persist_state
  wait_until "$((window_end_epoch + SETTLEMENT_DELAY_SEC))" "settling"

  if ! collector_ready; then
    ui_logo degraded
    echo "[edge][skip] collector unavailable at finalization: $HEALTH_URL" >&2
  else
    run_report
  fi

  if [[ "$RUN_ONCE" == "1" ]]; then
    exit 0
  fi

  advance_to_future_slot
  print_schedule
done
