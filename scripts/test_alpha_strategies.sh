#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

CONFIG_PATH="${CONFIG_PATH:-config.yaml}"
CSV_PATH="${CSV_PATH:-logs/alpha_context_markouts_v3.csv}"
HORIZON_SEC="${HORIZON_SEC:-600}"
PAYOUT_R="${PAYOUT_R:-0.8}"
CLUSTER_GAP_SEC="${CLUSTER_GAP_SEC:-5}"
RECENT_HOURS="${RECENT_HOURS:-6}"
MIN_SAMPLES="${MIN_SAMPLES:-10}"
TOP="${TOP:-100}"
SELECTED_ONLY="${SELECTED_ONLY:-1}"
EXECUTION_ALLOWED_ONLY="${EXECUTION_ALLOWED_ONLY:-0}"
research_config_value() {
    local key="$1"
    local fallback="$2"
    local configured
    configured="$(awk -v key="$key" '
        /^research_outputs:[[:space:]]*$/ { in_section=1; next }
        in_section && /^[^[:space:]]/ { in_section=0 }
        in_section && $1 == key ":" { print $2; exit }
    ' "$CONFIG_PATH" 2>/dev/null || true)"
    printf '%s\n' "${configured:-$fallback}"
}

REPORT_TEMPLATE="${REPORT_TEMPLATE:-$(research_config_value "alpha_context_edge_report_template" "artifacts/research_runs/alpha_strategy_test_{timestamp}.json")}"
REPORT_DIR="${REPORT_DIR:-$(dirname "$REPORT_TEMPLATE")}"
LIVE="${LIVE:-0}"
POLL_SEC="${POLL_SEC:-60}"
REPORT_INTERVAL_SEC="${REPORT_INTERVAL_SEC:-600}"

if [[ "$LIVE" != "1" && ! -f "$CSV_PATH" ]]; then
    printf '[错误] 找不到 Alpha 上下文结算 CSV：%s\n' "$CSV_PATH" >&2
    printf '[提示] 先重启服务并至少运行 10 分钟，等待 600 秒样本结算。\n' >&2
    exit 1
fi

mkdir -p "$REPORT_DIR"

run_report() {
    local timestamp output_json
    timestamp="$(date -u +%Y%m%dT%H%M%SZ)"
    output_json="${REPORT_TEMPLATE//\{timestamp\}/$timestamp}"

    local args=(
        --path "$CSV_PATH"
        --horizon-sec "$HORIZON_SEC"
        --payout-r "$PAYOUT_R"
        --cluster-gap-sec "$CLUSTER_GAP_SEC"
        --recent-hours "$RECENT_HOURS"
        --min-samples "$MIN_SAMPLES"
        --top "$TOP"
        --output-json "$output_json"
    )

    if [[ "$SELECTED_ONLY" == "1" ]]; then
        args+=(--selected-only)
    fi
    if [[ "$EXECUTION_ALLOWED_ONLY" == "1" ]]; then
        args+=(--execution-allowed-only)
    fi

    printf '[研究] Alpha 策略 10 分钟测试 | recent=%sh | min_samples=%s | selected_only=%s | cluster_gap=%ss\n' \
        "$RECENT_HOURS" "$MIN_SAMPLES" "$SELECTED_ONLY" "$CLUSTER_GAP_SEC"
    cargo run --release -- alpha-context-edge --config "$CONFIG_PATH" "${args[@]}"

    gzip -f "$output_json"
    printf '[归档] %s.gz\n' "$output_json"
}

if [[ "$LIVE" != "1" ]]; then
    run_report
    exit 0
fi

printf '[实时研究] 等待 %ss 轮询，至少每 %ss 刷新一次结算报告；按 Ctrl-C 停止。\n' \
    "$POLL_SEC" "$REPORT_INTERVAL_SEC"
last_row_count=0
last_report_epoch=0
while true; do
    if [[ -f "$CSV_PATH" ]]; then
        row_count="$(wc -l < "$CSV_PATH")"
        now_epoch="$(date +%s)"
        if (( row_count > 1 && row_count > last_row_count )); then
            if (( last_report_epoch == 0 || now_epoch - last_report_epoch >= REPORT_INTERVAL_SEC )); then
                run_report
                last_report_epoch="$now_epoch"
            fi
        fi
        last_row_count="$row_count"
    else
        printf '[实时研究] 等待 %s 生成...\n' "$CSV_PATH"
    fi
    sleep "$POLL_SEC"
done
