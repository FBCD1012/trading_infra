#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

mkdir -p logs
log_path="logs/strategy_display_$(date +%Y%m%d_%H%M%S).log"
bind_addr="127.0.0.1:8787"

args=("$@")
for ((i = 0; i < ${#args[@]}; i++)); do
  if [[ "${args[$i]}" == "--bind" && $((i + 1)) -lt ${#args[@]} ]]; then
    bind_addr="${args[$((i + 1))]}"
  fi
done

port="${bind_addr##*:}"

if command -v lsof >/dev/null 2>&1; then
  listener_pids="$(lsof -tiTCP:"${port}" -sTCP:LISTEN 2>/dev/null || true)"
  if [[ -n "$listener_pids" ]]; then
    listener_details="$(lsof -nP -iTCP:"${port}" -sTCP:LISTEN 2>/dev/null || true)"
    if echo "$listener_details" | awk 'NR > 1 {print $1}' | grep -vq '^trading_s'; then
      echo "[display] port ${port} is already used by a non-trading_system process:"
      echo "$listener_details"
      echo "[display] stop that process first, or pass another port with --bind 127.0.0.1:PORT"
      exit 1
    fi

    echo "[display] stopping old trading_system listener on port ${port}: ${listener_pids//$'\n'/ }"
    kill $listener_pids 2>/dev/null || true
    for _ in {1..20}; do
      if ! lsof -tiTCP:"${port}" -sTCP:LISTEN >/dev/null 2>&1; then
        break
      fi
      sleep 0.25
    done
  fi
fi

echo "[display] starting strategy display mode"
if [[ "${NO_DISPLAY_LOG:-0}" == "1" ]]; then
  echo "[display] log: disabled by NO_DISPLAY_LOG=1"
else
  echo "[display] log: ${log_path}"
fi
echo "[display] press Ctrl-C to stop"

if [[ "${NO_DISPLAY_LOG:-0}" == "1" ]]; then
  exec env RUST_LOG="${RUST_LOG:-error}" QUIET_TICKS=1 bash scripts/start_services.sh "$@"
else
  set +e
  RUST_LOG="${RUST_LOG:-error}" QUIET_TICKS=1 bash scripts/start_services.sh "$@" 2>&1 | tee "$log_path"
  status=${PIPESTATUS[0]}
  set -e

  exit "$status"
fi
