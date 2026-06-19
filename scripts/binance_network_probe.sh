#!/usr/bin/env bash
set -euo pipefail

EXPORT_FILE=""
ROUNDS="${BINANCE_PROBE_ROUNDS:-3}"
TIMEOUT_SECS="${BINANCE_PROBE_TIMEOUT_SECS:-4}"

usage() {
  cat <<'USAGE'
Usage:
  scripts/binance_network_probe.sh [--export-file PATH]

Measures Binance REST and WebSocket TLS latency from this machine and prints
recommended environment variables for the trading system.

Environment:
  BINANCE_PROBE_ROUNDS         Default: 3
  BINANCE_PROBE_TIMEOUT_SECS   Default: 4
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --export-file)
      EXPORT_FILE="${2:?missing value for --export-file}"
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

tmp_dir="$(mktemp -d "${TMPDIR:-/tmp}/binance_probe.XXXXXX")"
trap 'rm -rf "$tmp_dir"' EXIT

rest_results="${tmp_dir}/rest.tsv"
wss_results="${tmp_dir}/wss.tsv"
: >"$rest_results"
: >"$wss_results"

measure_rest_once() {
  local label="$1"
  local base="$2"
  local path="$3"
  curl -m "$TIMEOUT_SECS" -sS -o /dev/null \
    -w "${label}\t${base}\t%{time_connect}\t%{time_starttransfer}\t%{time_total}\n" \
    "${base}${path}" 2>/dev/null || true
}

measure_wss_once() {
  local label="$1"
  local base="$2"
  python3 - "$label" "$base" "$TIMEOUT_SECS" <<'PY' 2>/dev/null || true
import subprocess
import sys
import time
from urllib.parse import urlparse

label, base, timeout_s = sys.argv[1], sys.argv[2], float(sys.argv[3])
url = urlparse(base)
host = url.hostname
port = url.port or 443
started = time.perf_counter()
try:
    subprocess.run(
        ["openssl", "s_client", "-connect", f"{host}:{port}", "-servername", host],
        input=b"",
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        timeout=timeout_s,
        check=False,
    )
    elapsed = time.perf_counter() - started
    print(f"{label}\t{base}\t{elapsed:.6f}")
except Exception:
    pass
PY
}

echo "[network] probing Binance endpoints..."

for _ in $(seq 1 "$ROUNDS"); do
  measure_rest_once futures_rest https://fapi.binance.com /fapi/v1/time >>"$rest_results"
  measure_rest_once spot_rest https://api.binance.com /api/v3/time >>"$rest_results"

  measure_wss_once futures_ws wss://fstream.binance.com/market >>"$wss_results"
  measure_wss_once spot_ws_443 wss://stream.binance.com:443 >>"$wss_results"
  measure_wss_once spot_ws_9443 wss://stream.binance.com:9443 >>"$wss_results"
  measure_wss_once spot_ws_data wss://data-stream.binance.vision >>"$wss_results"
done

best_rest() {
  local label="$1"
  awk -F '\t' -v label="$label" '$1 == label {print $5 "\t" $2}' "$rest_results" \
    | sort -n \
    | head -n 1 \
    | cut -f2
}

best_wss() {
  local pattern="$1"
  awk -F '\t' -v pattern="$pattern" '$1 ~ pattern {print $3 "\t" $2}' "$wss_results" \
    | sort -n \
    | head -n 1 \
    | cut -f2
}

futures_rest="$(best_rest futures_rest)"
spot_rest="$(best_rest spot_rest)"
futures_ws="$(best_wss '^futures_ws$')"
spot_ws="$(best_wss '^spot_ws_')"

if [[ -z "$futures_rest" || -z "$spot_rest" || -z "$futures_ws" || -z "$spot_ws" ]]; then
  echo "[network] probe incomplete; keeping built-in defaults" >&2
  futures_rest="${futures_rest:-https://fapi.binance.com}"
  spot_rest="${spot_rest:-https://api.binance.com}"
  futures_ws="${futures_ws:-wss://fstream.binance.com/market}"
  spot_ws="${spot_ws:-wss://stream.binance.com:443}"
fi

{
  echo "export BINANCE_FUTURES_REST='${futures_rest}'"
  echo "export BINANCE_SPOT_REST='${spot_rest}'"
  echo "export BINANCE_FUTURES_WS='${futures_ws}'"
  echo "export BINANCE_SPOT_WS='${spot_ws}'"
  echo "export BINANCE_REST_CONNECT_TIMEOUT_MS='2000'"
  echo "export BINANCE_REST_TIMEOUT_MS='6000'"
  echo "export BINANCE_REST_POOL_IDLE_MS='90000'"
  echo "export BINANCE_REST_POOL_MAX_IDLE_PER_HOST='8'"
} | tee "${EXPORT_FILE:-/dev/stdout}" >/dev/null

echo "[network] selected:"
echo "  futures_rest=${futures_rest}"
echo "  spot_rest=${spot_rest}"
echo "  futures_ws=${futures_ws}"
echo "  spot_ws=${spot_ws}"
if [[ -n "$EXPORT_FILE" ]]; then
  echo "[network] env=${EXPORT_FILE}"
fi
