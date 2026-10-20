#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
RUNTIME_ROOT="${TRADING_RUNTIME_ROOT:-/Users/dongqing/trading_system}"
export TRADING_RUNTIME_ROOT="$RUNTIME_ROOT"
export FIXED_JOINT_ARTIFACT="${FIXED_JOINT_ARTIFACT:-$RUNTIME_ROOT/artifacts/research/v3_full_dynamic_live_20261005_v1/model.json}"
# Every model/collector identity writes an immutable generation. v1/v2/v3
# remain untouched for audit and can be listed by the display-only registry.
COLLECTION_GENERATION_ROOT="${CONTINUOUS_COLLECTION_GENERATION_ROOT:-$RUNTIME_ROOT/logs/continuous_depth_collection_generations}"
COLLECTION_BINARY="${FIXED_JOINT_BINARY:-$RUNTIME_ROOT/target/release/fixed_joint_probability_oos}"
COLLECTION_INHERITED_OUTPUT="${FIXED_JOINT_OUTPUT_DIR:-}"
COLLECTION_EXPLICIT_OUTPUT=0
COLLECTION_HELP=0
COLLECTION_RESOLVE_BINARY="$COLLECTION_BINARY"
COLLECTION_RESOLVE_ARTIFACT="$FIXED_JOINT_ARTIFACT"
collection_option_value=""
for collection_arg in "$@"; do
  if [[ -n "$collection_option_value" ]]; then
    case "$collection_option_value" in
      binary) COLLECTION_RESOLVE_BINARY="$collection_arg" ;;
      artifact) COLLECTION_RESOLVE_ARTIFACT="$collection_arg" ;;
    esac
    collection_option_value=""
    continue
  fi
  case "$collection_arg" in
    --output-dir|--output-dir=*) COLLECTION_EXPLICIT_OUTPUT=1 ;;
    --collector-binary) collection_option_value="binary" ;;
    --collector-binary=*) COLLECTION_RESOLVE_BINARY="${collection_arg#*=}" ;;
    --artifact) collection_option_value="artifact" ;;
    --artifact=*) COLLECTION_RESOLVE_ARTIFACT="${collection_arg#*=}" ;;
    --help|-h) COLLECTION_HELP=1 ;;
  esac
done
[[ -z "$collection_option_value" ]] || {
  printf '[失败] 采集启动参数缺少值\n' >&2
  exit 2
}
if [[ "$COLLECTION_EXPLICIT_OUTPUT" == 0 && "$COLLECTION_HELP" == 0 ]]; then
  resolve_generation=0
  case "${COLLECTION_INHERITED_OUTPUT%/}" in
    "")
      resolve_generation=1
      ;;
    "$RUNTIME_ROOT/logs/continuous_depth_collection_v1"|"$RUNTIME_ROOT/logs/continuous_depth_collection_v2"|"$RUNTIME_ROOT/logs/continuous_depth_collection_v3")
      resolve_generation=1
      ;;
  esac
  if ((resolve_generation == 1)); then
    generation_key="$("$COLLECTION_RESOLVE_BINARY" \
      --artifact "$COLLECTION_RESOLVE_ARTIFACT" \
      --output-dir "$COLLECTION_GENERATION_ROOT" \
      --collect-continuous-depth \
      --print-collection-generation-key)"
    [[ "$generation_key" =~ ^model-[0-9a-f]{64}-build-[0-9a-f]{64}$ ]] || {
      printf '[失败] 采集器返回无效代际身份: %s\n' "$generation_key" >&2
      exit 78
    }
    FIXED_JOINT_OUTPUT_DIR="$COLLECTION_GENERATION_ROOT/$generation_key"
    if [[ -n "$COLLECTION_INHERITED_OUTPUT" ]]; then
      printf '[目录] 已自动选择当前采集代际：%s｜旧数据保留：%s\n' \
        "$FIXED_JOINT_OUTPUT_DIR" "$COLLECTION_INHERITED_OUTPUT" >&2
    else
      printf '[目录] 已自动选择当前采集代际：%s\n' "$FIXED_JOINT_OUTPUT_DIR" >&2
    fi
  fi
fi
export FIXED_JOINT_OUTPUT_DIR="${FIXED_JOINT_OUTPUT_DIR:-$COLLECTION_GENERATION_ROOT}"
export FIXED_JOINT_UPSTREAM_LOG="${FIXED_JOINT_UPSTREAM_LOG:-$RUNTIME_ROOT/logs/continuous_depth_collection_upstream.log}"
# Only the frozen original inside this bundle provides context. No enhancement
# is run, fitted or promoted by collection mode. No samples expire here.
exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" --collect-continuous-depth "$@"
