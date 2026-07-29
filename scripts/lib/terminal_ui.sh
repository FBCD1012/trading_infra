#!/usr/bin/env bash

UI_PHOSPHOR_BRIGHT="1;38;5;48"
UI_PHOSPHOR="38;5;40"
UI_METADATA="38;5;65"
UI_AMBER="38;5;179"
UI_DANGER="1;38;5;203"
UI_DASHBOARD_ACTIVE=0

terminal_ui_enabled() {
  if [[ "${FORCE_COLOR:-0}" == "1" ]]; then
    return 0
  fi
  [[ -z "${NO_COLOR:-}" && "${TERM:-}" != "dumb" && -t 1 ]]
}

terminal_motion_enabled() {
  [[ -z "${NO_COLOR:-}" && "${TERM:-}" != "dumb" && -t 1 ]]
}

terminal_dashboard_enabled() {
  if [[ "${FBCD_FORCE_DASHBOARD:-0}" == "1" ]]; then
    return 0
  fi
  terminal_motion_enabled
}

ui_color() {
  local code="$1"
  shift
  if terminal_ui_enabled; then
    printf '\033[%sm%s\033[0m' "$code" "$*"
  else
    printf '%s' "$*"
  fi
}

ui_enter_dashboard() {
  terminal_dashboard_enabled || return 1
  [[ "$UI_DASHBOARD_ACTIVE" == "1" ]] && return 0
  UI_DASHBOARD_ACTIVE=1
  printf '\033[?1049h\033[2J\033[H\033[?25l'
}

ui_activate_log_region() {
  [[ "$UI_DASHBOARD_ACTIVE" == "1" ]] || return 0
  printf '\033[10;r\033[10;1H\033[?25h'
}

ui_restore_terminal() {
  if [[ "$UI_DASHBOARD_ACTIVE" == "1" ]]; then
    printf '\033[r\033[25m\033[0m\033[?25h\033[?1049l'
    UI_DASHBOARD_ACTIVE=0
  elif [[ -t 1 ]]; then
    printf '\033[0m\033[?25h'
  fi
}

ui_brand_lines() {
  printf '%s\n' \
    '    ______ ____  ______ ____' \
    '   / ____// __ )/ ____// __ \' \
    '  / /_   / __  / /    / / / /' \
    ' / __/  / /_/ / /___ / /_/ /' \
    '/_/    /_____/\____/ /_____/' \
    '' \
    '        FBCD // EVENT HORIZON' \
    '   ALPHA + SETTLEMENT CONTROL SYSTEM'
}

ui_brand_static() {
  local line
  while IFS= read -r line; do
    ui_color "$UI_PHOSPHOR_BRIGHT" "$line"
    printf '\n'
  done < <(ui_brand_lines)
}

ui_brand_intro() {
  if ! terminal_dashboard_enabled; then
    ui_brand_static
    return
  fi

  local lines=()
  local line width partial
  while IFS= read -r line; do
    lines+=("$line")
  done < <(ui_brand_lines)

  ui_enter_dashboard
  for line in "${lines[@]}"; do
    printf '\n'
  done
  for width in 8 16 24 32 40 80; do
    printf '\033[%dA' "${#lines[@]}"
    for line in "${lines[@]}"; do
      partial="${line:0:width}"
      printf '\033[2K'
      ui_color "$UI_PHOSPHOR" "$partial"
      printf '\n'
    done
    sleep "${FBCD_SCAN_DELAY_SEC:-0.035}"
  done
  printf '\033[%dA' "${#lines[@]}"
  for line in "${lines[@]}"; do
    printf '\033[2K'
    ui_color "5;$UI_PHOSPHOR_BRIGHT" "$line"
    printf '\n'
  done
  sleep "${FBCD_FLASH_DELAY_SEC:-0.08}"
  ui_activate_log_region
}

ui_self_check() {
  local index="$1"
  local label="$2"
  local state="$3"
  local result="$4"
  local dot_count dots code
  dot_count=$((28 - ${#label}))
  if [[ "$dot_count" -lt 3 ]]; then
    dot_count=3
  fi
  printf -v dots '%*s' "$dot_count" ''
  dots="${dots// /.}"
  case "$state" in
    ready|live) code="$UI_PHOSPHOR_BRIGHT" ;;
    wait|warming|bypass|degraded) code="$UI_AMBER" ;;
    error) code="$UI_DANGER" ;;
    *) code="$UI_METADATA" ;;
  esac
  ui_color "$UI_METADATA" "[$index] $label $dots"
  printf ' '
  ui_color "$code" "$result"
  printf '\n'
  if terminal_motion_enabled; then
    sleep "${FBCD_CHECK_DELAY_SEC:-0.08}"
  fi
}

ui_status() {
  local state="$1"
  shift
  local marker code
  case "$state" in
    ready) marker="[OK]"; code="$UI_PHOSPHOR_BRIGHT" ;;
    wait) marker="[..]"; code="$UI_AMBER" ;;
    error) marker="[!!]"; code="$UI_DANGER" ;;
    *) marker="[::]"; code="$UI_METADATA" ;;
  esac
  ui_color "$code" "$marker"
  ui_color "$UI_METADATA" " $*"
  printf '\n'
}

ui_stage() {
  ui_color "$UI_PHOSPHOR" "== $* =="
  printf '\n'
}

ui_service_state_label() {
  local state="${1:-info}"
  case "$state" in
    ready) printf 'READY' ;;
    live) printf 'LIVE' ;;
    warming|wait) printf 'WARMING' ;;
    degraded) printf 'DEGRADED' ;;
    error) printf 'ERROR' ;;
    writing) printf 'WRITING' ;;
    starting) printf 'STARTING' ;;
    *) printf 'INFO' ;;
  esac
}

ui_service_state() {
  local state="${1:-info}"
  local label code
  label="$(ui_service_state_label "$state")"
  case "$state" in
    ready|live) code="$UI_PHOSPHOR_BRIGHT" ;;
    warming|wait|degraded) code="$UI_AMBER" ;;
    error) code="$UI_DANGER" ;;
    *) code="$UI_METADATA" ;;
  esac
  ui_color "$code" "[$label]"
}

ui_panel_border() {
  local code="${1:-$UI_METADATA}"
  ui_color "$code" "+------------------------------------------------------------------+"
  printf '\n'
}

ui_panel_line() {
  local value="$1"
  local rendered
  printf -v rendered '| %-64s |' "$value"
  ui_color "$UI_METADATA" "$rendered"
  printf '\n'
}

ui_session_header() {
  local title="${1:-RESEARCH SESSION}"
  local detail="${2:-BTCUSDT PERPETUAL}"
  ui_panel_border "$UI_METADATA"
  ui_panel_line "FBCD // EVENT HORIZON / $title"
  ui_panel_line "$detail"
  ui_panel_border "$UI_METADATA"
}

ui_panel() {
  local title="$1"
  local state="$2"
  local summary="$3"
  shift 3

  local heading label summary_width summary_line
  printf -v heading '+-- %-63s+' "$title"
  ui_color "$UI_METADATA" "$heading"
  printf '\n'
  label="$(ui_service_state_label "$state")"
  summary_width=$((61 - ${#label}))
  ui_color "$UI_METADATA" '| '
  ui_service_state "$state"
  printf -v summary_line ' %-*s |' "$summary_width" "$summary"
  ui_color "$UI_METADATA" "$summary_line"
  printf '\n'
  while [[ $# -gt 0 ]]; do
    ui_panel_line "$1"
    shift
  done
  ui_panel_border "$UI_METADATA"
}

ui_repo_path() {
  local path="$1"
  local root="${BTC_ALPHA_ROOT:-}"
  if [[ -n "$root" && "$path" == "$root/"* ]]; then
    printf '%s' "${path#"$root/"}"
  else
    printf '%s' "$path"
  fi
}

ui_logo() {
  local state="${1:-startup}"
  local title mark code
  case "$state" in
    startup) title="startup | SYSTEM STARTUP"; mark="[>>]"; code="$UI_PHOSPHOR" ;;
    warmup) title="warmup | LIQUIDITY WARMUP"; mark="[..]"; code="$UI_AMBER" ;;
    ready) title="ready | MARKET READY"; mark="[OK]"; code="$UI_PHOSPHOR_BRIGHT" ;;
    live) title="live | LIVE ALPHA"; mark="[ON]"; code="$UI_PHOSPHOR_BRIGHT" ;;
    research) title="research | MICROSTRUCTURE RESEARCH"; mark="[R ]"; code="$UI_PHOSPHOR" ;;
    paper) title="paper | EVENT CONTRACT PAPER"; mark="[P ]"; code="$UI_PHOSPHOR" ;;
    degraded) title="degraded | DEGRADED MODE"; mark="[!!]"; code="$UI_DANGER" ;;
    *) title="$state | TRADING SYSTEM"; mark="[::]"; code="$UI_METADATA" ;;
  esac
  ui_color "$code" "  $mark  +----------------------+"
  printf '\n'
  ui_color "$code" "        FBCD // EVENT HORIZON / $title"
  printf '\n'
  ui_color "$code" "  $mark  +----------------------+"
  printf '\n'
}

ui_banner() {
  ui_brand_static
  ui_color "$UI_METADATA" "        EVENT CONTRACT PAPER MODULE"
  printf '\n'
}
