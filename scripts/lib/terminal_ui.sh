#!/usr/bin/env bash

terminal_ui_enabled() {
  if [[ "${FORCE_COLOR:-0}" == "1" ]]; then
    return 0
  fi
  [[ -z "${NO_COLOR:-}" && "${TERM:-}" != "dumb" && -t 1 ]]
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

ui_status() {
  local state="$1"
  shift
  local marker code
  case "$state" in
    ready) marker="[OK]"; code="1;32" ;;
    wait) marker="[..]"; code="1;33" ;;
    error) marker="[!!]"; code="1;31" ;;
    *) marker="[::]"; code="1;36" ;;
  esac
  ui_color "$code" "$marker"
  printf ' %s\n' "$*"
}

ui_stage() {
  ui_color "1;36" "== $* =="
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
    ready) code="1;32" ;;
    live) code="1;35" ;;
    warming|wait|degraded) code="1;33" ;;
    error) code="1;31" ;;
    *) code="1;36" ;;
  esac
  ui_color "$code" "[$label]"
}

ui_panel_border() {
  local code="${1:-1;36}"
  ui_color "$code" "+------------------------------------------------------------------+"
  printf '\n'
}

ui_panel_line() {
  local value="$1"
  printf '| %-64s |\n' "$value"
}

ui_session_header() {
  local title="${1:-RESEARCH SESSION}"
  local detail="${2:-BTCUSDT PERPETUAL}"
  ui_panel_border "1;36"
  ui_panel_line "BTC ALPHA / $title"
  ui_panel_line "$detail"
  ui_panel_border "1;36"
}

ui_panel() {
  local title="$1"
  local state="$2"
  local summary="$3"
  shift 3

  printf '+-- %-63s+\n' "$title"
  local label summary_width
  label="$(ui_service_state_label "$state")"
  summary_width=$((61 - ${#label}))
  printf '| '
  ui_service_state "$state"
  printf ' %-*s |\n' "$summary_width" "$summary"
  while [[ $# -gt 0 ]]; do
    ui_panel_line "$1"
    shift
  done
  ui_panel_border "1;36"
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
    startup) title="startup | SYSTEM STARTUP"; mark="[>>]"; code="1;36" ;;
    warmup) title="warmup | LIQUIDITY WARMUP"; mark="[..]"; code="1;33" ;;
    ready) title="ready | MARKET READY"; mark="[OK]"; code="1;32" ;;
    live) title="live | LIVE ALPHA"; mark="[ON]"; code="1;35" ;;
    research) title="research | MICROSTRUCTURE RESEARCH"; mark="[R ]"; code="1;34" ;;
    paper) title="paper | EVENT CONTRACT PAPER"; mark="[P ]"; code="1;36" ;;
    degraded) title="degraded | DEGRADED MODE"; mark="[!!]"; code="1;31" ;;
    *) title="$state | TRADING SYSTEM"; mark="[::]"; code="1;36" ;;
  esac
  ui_color "$code" "  $mark  +----------------------+"
  printf '\n'
  ui_color "$code" "        BTC ALPHA / $title"
  printf '\n'
  ui_color "$code" "  $mark  +----------------------+"
  printf '\n'
}

ui_banner() {
  local lines=(
    ' ____  _____  ____     _    _     ____  _   _    _'
    '| __ )|_   _|/ ___|   / \  | |   |  _ \| | | |  / \'
    '|  _ \  | | | |      / _ \ | |   | |_) | |_| | / _ \'
    '| |_) | | | | |___  / ___ \| |___|  __/|  _  |/ ___ \'
    '|____/  |_|  \____|/_/   \_\_____|_|   |_| |_/_/   \_\'
    ''
    ' ____   _    ____  _____ ____'
    '|  _ \ / \  |  _ \| ____|  _ \'
    '| |_) / _ \ | |_) |  _| | |_) |'
    '|  __/ ___ \|  __/| |___|  _ <'
    '|_| /_/   \_\_|   |_____|_| \_\'
    '             BTC ALPHA PAPER'
  )
  local line
  for line in "${lines[@]}"; do
    if terminal_ui_enabled; then
      ui_color "1;36" "$line"
    else
      printf '%s' "$line"
    fi
    printf '\n'
  done
}
