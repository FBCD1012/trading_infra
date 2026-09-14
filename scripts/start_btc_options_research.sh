#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source "$ROOT_DIR/scripts/lib/binance_rest_gateway.sh"
ENV_FILE="$ROOT_DIR/.env"
if [[ -f "$ENV_FILE" ]]; then
  set -a
  # shellcheck source=/dev/null
  source "$ENV_FILE"
  set +a
fi
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
SOURCE="${BTC_OPTIONS_SOURCE:-deribit}"
BINARY="${BTC_OPTIONS_BINARY:-}"
OUTPUT_DIR="${BTC_OPTIONS_OUTPUT_DIR:-}"
INTERVAL_SEC="${BTC_OPTIONS_INTERVAL_SEC:-5}"
MARKET_REFRESH_SEC="${BTC_OPTIONS_MARKET_REFRESH_SEC:-30}"
SNAPSHOT_INTERVAL_SEC="${BTC_OPTIONS_SNAPSHOT_INTERVAL_SEC:-30}"
MINIMUM_FREE_GIB="${BTC_OPTIONS_MINIMUM_FREE_GIB:-15}"
PORTRAIT_INTERVAL_SEC="${BTC_OPTIONS_PORTRAIT_INTERVAL_SEC:-60}"
BLOCK_TRADE_INTERVAL_SEC="${BTC_OPTIONS_BLOCK_TRADE_INTERVAL_SEC:-30}"
LARGE_TRADE_MIN_NOTIONAL_USDT="${BTC_OPTIONS_LARGE_TRADE_MIN_NOTIONAL_USDT:-50000}"
LARGE_TRADE_QUANTILE="${BTC_OPTIONS_LARGE_TRADE_QUANTILE:-0.99}"
LARGE_TRADE_MIN_REFERENCE_SAMPLES="${BTC_OPTIONS_LARGE_TRADE_MIN_REFERENCE_SAMPLES:-100}"
PROXY_URL="${BTC_OPTIONS_PROXY:-${HTTPS_PROXY:-}}"
BUILD=0
ONCE=0
BINARY_EXPLICIT=0

select_source_defaults() {
  case "$SOURCE" in
    deribit)
      [[ -n "$BINARY" ]] || BINARY="$ROOT_DIR/target/release/btc_options_deribit_research"
      [[ -n "$OUTPUT_DIR" ]] || OUTPUT_DIR="$RUNTIME_ROOT/logs/btc_options_deribit_v1"
      ;;
    binance)
      [[ -n "$BINARY" ]] || BINARY="$ROOT_DIR/target/release/btc_options_research"
      [[ -n "$OUTPUT_DIR" ]] || OUTPUT_DIR="$RUNTIME_ROOT/logs/btc_options_research_v3"
      ;;
    *) printf '[失败] --source 只支持 deribit 或 binance: %s\n' "$SOURCE" >&2; exit 2 ;;
  esac
}

usage() {
  printf '%s\n' \
    "Usage: scripts/start_btc_options_research.sh [options]" "" \
    "Starts only the public BTC options research collector." \
    "It does not start Alpha, M2/M3, Path, Wall, Joint, or trading." "" \
    "  --source deribit|binance  Default: deribit" \
    "  --binary PATH" \
    "  --output-dir PATH" \
    "  --interval-sec N" \
    "  --market-refresh-sec N" \
    "  --snapshot-interval-sec N  Deribit research snapshot cadence" \
    "  --minimum-free-gib N" \
    "  --portrait-interval-sec N" \
    "  --block-trade-interval-sec N" \
    "  --large-trade-min-notional-usdt N" \
    "  --large-trade-quantile Q" \
    "  --large-trade-min-reference-samples N" \
    "  --proxy URL" \
    "  --build              Force a release rebuild (use after changing options code)" \
    "  --once               Collect one snapshot and exit" \
    "  -h, --help"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --source) SOURCE="${2:?missing value}"; shift 2 ;;
    --binary) BINARY="${2:?missing value}"; BINARY_EXPLICIT=1; shift 2 ;;
    --output-dir) OUTPUT_DIR="${2:?missing value}"; shift 2 ;;
    --interval-sec) INTERVAL_SEC="${2:?missing value}"; shift 2 ;;
    --market-refresh-sec) MARKET_REFRESH_SEC="${2:?missing value}"; shift 2 ;;
    --snapshot-interval-sec) SNAPSHOT_INTERVAL_SEC="${2:?missing value}"; shift 2 ;;
    --minimum-free-gib) MINIMUM_FREE_GIB="${2:?missing value}"; shift 2 ;;
    --portrait-interval-sec) PORTRAIT_INTERVAL_SEC="${2:?missing value}"; shift 2 ;;
    --block-trade-interval-sec) BLOCK_TRADE_INTERVAL_SEC="${2:?missing value}"; shift 2 ;;
    --large-trade-min-notional-usdt) LARGE_TRADE_MIN_NOTIONAL_USDT="${2:?missing value}"; shift 2 ;;
    --large-trade-quantile) LARGE_TRADE_QUANTILE="${2:?missing value}"; shift 2 ;;
    --large-trade-min-reference-samples) LARGE_TRADE_MIN_REFERENCE_SAMPLES="${2:?missing value}"; shift 2 ;;
    --proxy) PROXY_URL="${2:?missing value}"; shift 2 ;;
    --build) BUILD=1; shift ;;
    --once) ONCE=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) printf 'unknown option: %s\n' "$1" >&2; usage >&2; exit 2 ;;
  esac
done

select_source_defaults

if [[ "$SOURCE" == "deribit" ]]; then
  if [[ -n "${TELEGRAM_BOT_TOKEN:-}" && -z "${TELEGRAM_CHAT_ID:-}" ]] || \
     [[ -z "${TELEGRAM_BOT_TOKEN:-}" && -n "${TELEGRAM_CHAT_ID:-}" ]]; then
    printf '[失败] Telegram 推送需要同时设置 TELEGRAM_BOT_TOKEN 和 TELEGRAM_CHAT_ID；不会显示密钥。\n' >&2
    exit 2
  fi
fi

binary_is_compatible() {
  [[ -x "$BINARY" ]] || return 1
  if [[ "$SOURCE" == "deribit" ]]; then
    "$BINARY" --help 2>&1 | grep -q -- '--maximum-book-contracts'
  else
    "$BINARY" --help 2>&1 | grep -q -- '--large-trade-min-notional-usdt'
  fi
}

binary_is_current() {
  # trading-research is a shared crate: unrelated path/joint edits used to make
  # this launcher rebuild the BTC-options binary. Reuse a compatible release by
  # default; after changing BTC-options code, start once with --build.
  binary_is_compatible
}

if ((BUILD == 0)) && ! binary_is_current; then
  if ((BINARY_EXPLICIT == 1)); then
    printf '[失败] 指定的程序版本过旧，不支持当前启动脚本: %s\n' "$BINARY" >&2
    printf '请提供新版程序，或移除 --binary 让脚本自动构建。\n' >&2
    exit 78
  fi
  printf '[更新] Release程序缺失或版本过旧，将自动重新构建\n'
  BUILD=1
fi

if ((BUILD == 1)); then
  printf '[构建] BTC Options 独立研究程序 · source=%s\n' "$SOURCE"
  BIN_NAME="btc_options_research"
  [[ "$SOURCE" != "deribit" ]] || BIN_NAME="btc_options_deribit_research"
  cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --release \
    -p trading-research --bin "$BIN_NAME"
  if [[ "$SOURCE" == "binance" ]]; then
    cargo build --manifest-path "$ROOT_DIR/Cargo.toml" --release \
      -p trading-infra --bin binance_rest_gateway
  fi
  BINARY="$ROOT_DIR/target/release/$BIN_NAME"
fi

[[ -x "$BINARY" ]] || { printf '[失败] 程序不可执行: %s\n' "$BINARY" >&2; exit 78; }
mkdir -p "$OUTPUT_DIR"

if [[ "$SOURCE" == "binance" ]]; then
  [[ -z "$PROXY_URL" ]] || BINANCE_REST_PROXY_URL="$PROXY_URL"
  BINANCE_REST_GATEWAY_BINARY="${BINANCE_REST_GATEWAY_BINARY:-$ROOT_DIR/target/release/binance_rest_gateway}"
  export BINANCE_REST_CALLER_ID="${BINANCE_REST_CALLER_ID:-btc-options-research}"
  binance_rest_gateway_ensure "$ROOT_DIR/config.yaml"
fi

if ((BUILD == 0)); then
  printf '[复用] 已使用现有兼容 Release；期权代码更新后可加 --build 手动重建\n'
fi

args=(
  --output-dir "$OUTPUT_DIR"
  --interval-sec "$INTERVAL_SEC"
  --market-refresh-sec "$MARKET_REFRESH_SEC"
  --minimum-free-gib "$MINIMUM_FREE_GIB"
)
if [[ "$SOURCE" == "binance" ]]; then
  args+=(
    --portrait-interval-sec "$PORTRAIT_INTERVAL_SEC"
    --block-trade-interval-sec "$BLOCK_TRADE_INTERVAL_SEC"
    --large-trade-min-notional-usdt "$LARGE_TRADE_MIN_NOTIONAL_USDT"
    --large-trade-quantile "$LARGE_TRADE_QUANTILE"
    --large-trade-min-reference-samples "$LARGE_TRADE_MIN_REFERENCE_SAMPLES"
  )
else
  args+=(--snapshot-interval-sec "$SNAPSHOT_INTERVAL_SEC")
fi
if [[ "$SOURCE" != "binance" && -n "$PROXY_URL" ]]; then
  args+=(--proxy "$PROXY_URL")
fi
((ONCE == 0)) || args+=(--once)

printf '[一键启动] 仅 BTC Options 行情 · source=%s · 输出=%s\n' "$SOURCE" "$OUTPUT_DIR"
if [[ "$SOURCE" == "deribit" ]]; then
  if [[ -n "${TELEGRAM_BOT_TOKEN:-}" ]]; then
    printf '[推送] Telegram 群消息已启用 · 大单即时 · 结构每10分钟\n'
  else
    printf '[推送] Telegram 未配置 · 仅本地研究采集\n'
  fi
fi
exec "$BINARY" "${args[@]}"
