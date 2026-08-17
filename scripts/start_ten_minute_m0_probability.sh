#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
CONFIG_PATH="${1:-$PROJECT_ROOT/config.yaml}"
BINARY="${TEN_MINUTE_M0_BINARY:-$PROJECT_ROOT/target/release/trading_research}"

if [[ ! -x "$BINARY" ]]; then
  echo "未找到 release 程序：$BINARY" >&2
  echo "请先在项目目录完成 release 编译。" >&2
  exit 127
fi

if [[ ! -f "$CONFIG_PATH" ]]; then
  echo "未找到配置文件：$CONFIG_PATH" >&2
  exit 2
fi

cd "$PROJECT_ROOT"
exec "$BINARY" ten-minute-m0-probability --config "$CONFIG_PATH"
