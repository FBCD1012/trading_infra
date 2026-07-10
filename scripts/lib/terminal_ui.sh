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
