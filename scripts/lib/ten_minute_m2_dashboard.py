#!/usr/bin/env python3
"""Render the frozen M2/M3 research lifecycle without execution language."""

from __future__ import annotations

import argparse
import hashlib
import json
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import NamedTuple


CHINA_TZ = timezone(timedelta(hours=8))
MODEL_ORDER = (
    ("m2_z_only.v2", "模型1 M2-Z"),
    ("m2_z_momentum.v2", "模型2 M2-Z+动量"),
    ("m3_distance_shadow.v2", "模型3 M3距离"),
)
SHORT_LABELS = {
    "m2_z_only.v2": "M2-Z",
    "m2_z_momentum.v2": "M2-Z+动量",
    "m3_distance_shadow.v2": "M3距离",
}
EVENT_LABELS = {
    "m2_z_only.v2": "M2-Z",
    "m2_z_momentum.v2": "M2+动量",
    "m3_distance_shadow.v2": "M3",
}


class PredictionSummary(NamedTuple):
    parts: tuple[str, ...]
    majority: str


def active_model_order(candidates: dict) -> tuple[tuple[str, str], ...]:
    return tuple(item for item in MODEL_ORDER if item[0] in candidates)


def model_count_label(count: int) -> str:
    return {2: "双模型", 3: "三模型"}.get(count, f"{count}模型")


def read_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {}
    return value if isinstance(value, dict) else {}


def format_local_time(timestamp_ms, milliseconds=False) -> str:
    try:
        value = int(timestamp_ms)
        current = datetime.fromtimestamp(value / 1000.0, tz=CHINA_TZ)
    except (TypeError, ValueError, OSError, OverflowError):
        return "--"
    return current.strftime("%H:%M:%S.%f")[:-3] if milliseconds else current.strftime("%H:%M:%S")


def format_countdown(delta_ms) -> str:
    try:
        total_seconds = max(0, int(delta_ms) // 1000)
    except (TypeError, ValueError):
        return "--:--"
    minutes, seconds = divmod(total_seconds, 60)
    return f"{minutes:02d}:{seconds:02d}"


def research_lean(probability) -> str:
    try:
        probability = float(probability)
    except (TypeError, ValueError):
        return "--"
    if abs(probability - 0.5) < 1e-12:
        return "NEUTRAL"
    return "UP" if probability > 0.5 else "DOWN"


def format_prediction_summary(candidates: dict) -> PredictionSummary:
    parts = []
    up_votes = 0
    down_votes = 0
    for model_key, _ in active_model_order(candidates):
        candidate = candidates.get(model_key) or {}
        prediction = candidate.get("prediction") or {}
        label = EVENT_LABELS[model_key]
        if prediction:
            up_probability = float(prediction.get("up_probability", 0.5))
            if abs(up_probability - 0.5) < 1e-12:
                parts.append(f"{label}=中性 50.0%")
            elif up_probability > 0.5:
                up_votes += 1
                parts.append(f"{label}=UP {up_probability * 100.0:.1f}%")
            else:
                down_votes += 1
                parts.append(f"{label}=DOWN {(1.0 - up_probability) * 100.0:.1f}%")
            continue
        lifecycle = str(candidate.get("lifecycle", "waiting_for_observation"))
        if lifecycle in {"waiting_for_window", "waiting_for_observation"}:
            parts.append(f"{label}=WAIT")
        else:
            reason = candidate.get("reason") or "unknown"
            parts.append(f"{label}=不可评估({reason})")
    if up_votes == 0 and down_votes == 0:
        majority = "无结论"
    elif up_votes == down_votes:
        majority = f"分歧 {up_votes}:{down_votes}"
    elif up_votes > down_votes:
        majority = f"UP {up_votes}:{down_votes}"
    else:
        majority = f"DOWN {down_votes}:{up_votes}"
    return PredictionSummary(tuple(parts), majority)


def render_compact_status(state: dict, now_ms: int | None = None) -> str:
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    events = state.get("events") if isinstance(state, dict) else None
    active_events = [
        event
        for event in (events or [])
        if int(event.get("target_settlement_ms", 0) or 0) > now_ms
    ]
    if active_events:
        event = max(active_events, key=lambda value: int(value.get("window_start_ms", 0)))
        remaining_ms = int(event.get("target_settlement_ms", now_ms)) - now_ms
        window_line = (
            f"[窗口] {format_local_time(event.get('window_start_ms'))}→"
            f"{format_local_time(event.get('target_settlement_ms'))} | "
            f"结算倒计时={format_countdown(remaining_ms)}"
        )
    elif events:
        window_line = "[窗口] 上一窗口已到结算边界，等待后台切换下一窗口"
    else:
        window_line = "[窗口] 等待后台首次出数"
    updated_at_ms = int((state or {}).get("updated_at_ms", 0) or 0)
    live_status = "RUNNING" if updated_at_ms and now_ms - updated_at_ms <= 15_000 else "STALE"
    return "\n".join(
        [
            window_line,
            f"[状态] live_shadow={live_status} | RESEARCH ONLY | NO TRADE",
        ]
    )


def _prediction_identity(model_key: str, candidate: dict) -> str:
    prediction = candidate.get("prediction") or {}
    if prediction:
        return ":".join(
            [
                model_key,
                str(prediction.get("model_version", "--")),
                str(prediction.get("predicted_at_ms", "--")),
            ]
        )
    return ":".join(
        [
            model_key,
            str(candidate.get("lifecycle", "--")),
            str(candidate.get("reason") or "--"),
        ]
    )


def _identity_digest(parts: list[str]) -> str:
    return hashlib.sha256("|".join(parts).encode("utf-8")).hexdigest()[:12]


def _prediction_line(label: str, candidates: dict) -> str:
    summary = format_prediction_summary(candidates)
    return f"[{label}] " + " | ".join(summary.parts) + f" | 多数={summary.majority}"


def _settlement_event_line(event: dict) -> str:
    settlement = event.get("settlement") or {}
    parts = [f"[结果结算] 实际={str(settlement.get('outcome', '--')).upper()}"]
    candidates = event.get("candidates") or {}
    for model_key, _ in active_model_order(candidates):
        result = candidates.get(model_key, {}).get("result")
        result_text = str(result).replace("_", " ").upper() if result else "不可评估"
        parts.append(f"{EVENT_LABELS[model_key]}={result_text}")
    parts.append(f"lag={settlement.get('lag_ms', '--')}ms")
    return " | ".join(parts)


def lifecycle_events(state: dict) -> list[tuple[str, str]]:
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return []
    records = []
    for event in sorted(events, key=lambda value: int(value.get("window_start_ms", 0))):
        event_id = str(event.get("event_cluster_id", "--"))
        window_start_ms = int(event.get("window_start_ms", 0) or 0)
        target_ms = int(event.get("target_settlement_ms", 0) or 0)
        candidates = event.get("candidates") or {}
        m2_scheduled = (candidates.get("m2_z_only.v2") or {}).get(
            "scheduled_observation_ms"
        )
        m3_scheduled = (candidates.get("m3_distance_shadow.v2") or {}).get(
            "scheduled_observation_ms"
        )
        records.append(
            (
                f"window:{event_id}:{window_start_ms}",
                f"[窗口开始] {format_local_time(window_start_ms)}→{format_local_time(target_ms)} | "
                f"M2出数={format_local_time(m2_scheduled)} | "
                f"M3出数={format_local_time(m3_scheduled)}",
            )
        )

        frozen = []
        model_order = active_model_order(candidates)
        for model_key, _ in model_order:
            candidate = candidates.get(model_key) or {}
            prediction = candidate.get("prediction") or {}
            if prediction:
                frozen.append((model_key, candidate, int(prediction.get("predicted_at_ms", 0))))
        if frozen:
            first_prediction_ms = min(value[2] for value in frozen)
            first_identities = [
                _prediction_identity(model_key, candidate)
                for model_key, candidate, predicted_at_ms in frozen
                if predicted_at_ms == first_prediction_ms
            ]
            records.append(
                (
                    f"prediction-start:{event_id}:{_identity_digest(first_identities)}",
                    _prediction_line("预测开始", candidates),
                )
            )

        terminal_candidates = []
        for model_key, _ in model_order:
            candidate = candidates.get(model_key) or {}
            lifecycle = str(candidate.get("lifecycle", "waiting_for_observation"))
            if candidate.get("prediction") or lifecycle not in {
                "waiting_for_window",
                "waiting_for_observation",
            }:
                terminal_candidates.append((model_key, candidate))
        if candidates and len(terminal_candidates) == len(model_order):
            identities = [
                _prediction_identity(model_key, candidate)
                for model_key, candidate in terminal_candidates
            ]
            records.append(
                (
                    f"prediction-complete:{event_id}:{_identity_digest(identities)}",
                    _prediction_line("预测完成", candidates),
                )
            )

        settlement = event.get("settlement") or {}
        if settlement:
            settlement_time_ms = int(settlement.get("settlement_time_ms", 0) or 0)
            records.append(
                (
                    f"settlement:{event_id}:{settlement_time_ms}",
                    _settlement_event_line(event),
                )
            )
    return records


def format_model_row(model_key: str, label: str, candidate: dict, now_ms: int) -> str:
    prediction = candidate.get("prediction") or {}
    if prediction:
        up_probability = float(prediction.get("up_probability", 0.0))
        down_probability = float(prediction.get("down_probability", 1.0 - up_probability))
        return (
            f"[{label}] P(UP)={up_probability:.4f} · P(DOWN)={down_probability:.4f} · "
            f"倾向={research_lean(up_probability)} · "
            f"出数={format_local_time(prediction.get('predicted_at_ms'), milliseconds=True)} · "
            f"snapshot_age={prediction.get('snapshot_age_ms', '--')}ms"
        )
    lifecycle = str(candidate.get("lifecycle", "waiting_for_observation"))
    scheduled_ms = candidate.get("scheduled_observation_ms")
    if lifecycle in {"waiting_for_window", "waiting_for_observation"}:
        return (
            f"[{label}] WAIT · 预计出数={format_local_time(scheduled_ms)} · "
            f"倒计时={format_countdown(int(scheduled_ms) - now_ms) if scheduled_ms is not None else '--:--'}"
        )
    reason = candidate.get("reason") or "unknown"
    return f"[{label}] NOT EVALUABLE · 原因={reason}"


def format_settlement(
    event: dict, settlement_label: str = "结算", result_label: str = "结果"
) -> list[str]:
    settlement = event.get("settlement") or {}
    if not settlement:
        return [f"[{settlement_label}] 等待固定边界结果"]
    change_usdt = float(settlement.get("price_change_usdt", 0.0))
    change_bps = float(settlement.get("price_change_bps", 0.0))
    lines = [
        f"[{settlement_label}] "
        f"开盘={float(settlement.get('strike_price', event.get('strike_price', 0.0))):.4f} · "
        f"结算={float(settlement.get('settlement_price', 0.0)):.4f} · "
        f"变化={change_usdt:+.4f}/{change_bps:+.2f}bps · "
        f"实际={str(settlement.get('outcome', '--')).upper()} · "
        f"时间={format_local_time(settlement.get('settlement_time_ms'), milliseconds=True)} · "
        f"lag={settlement.get('lag_ms', '--')}ms · "
        f"source={settlement.get('settlement_price_source', '--')}"
    ]
    results = []
    candidates = event.get("candidates") or {}
    for model_key, _ in active_model_order(candidates):
        candidate = candidates.get(model_key) or {}
        result = str(candidate.get("result") or "NOT EVALUABLE").replace("_", " ").upper()
        brier = candidate.get("brier")
        brier_text = f"{float(brier):.6f}" if brier is not None else "--"
        results.append(f"{SHORT_LABELS[model_key]}={result}/Brier={brier_text}")
    lines.append(f"[{result_label}] " + " · ".join(results))
    return lines


def format_oos_metrics(report: dict) -> list[str]:
    candidates = report.get("candidates") or {}
    lines = []
    for model_key, label in active_model_order(candidates):
        candidate = candidates.get(model_key) or {}
        metrics = candidate.get("metrics") or {}
        if not metrics:
            lines.append(f"[OOS {label}] n={candidate.get('events', 0)} · 等待未来样本")
            continue
        lines.append(
            f"[OOS {label}] n={candidate.get('events', metrics.get('events', 0))} · "
            f"Brier={float(metrics.get('brier', 0.0)):.6f} · "
            f"LogLoss={float(metrics.get('log_loss', 0.0)):.6f} · "
            f"AUC={float(metrics.get('auc', 0.0)):.6f} · "
            f"ECE={float(metrics.get('ece', 0.0)):.6f}"
        )
    return lines


def render_dashboard(state: dict, report: dict, now_ms: int | None = None) -> str:
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return "\n".join(
            [
                "[三模型] 等待后台首次出数 · RESEARCH ONLY · NO TRADE",
                "[安全] 研究观察 · 禁止交易 · actionable=false",
            ]
        )
    event = max(events, key=lambda value: int(value.get("window_start_ms", 0)))
    candidates = event.get("candidates") or {}
    model_count = len(active_model_order(candidates))
    remaining_ms = int(event.get("target_settlement_ms", now_ms)) - now_ms
    lines = [
        f"[{model_count_label(model_count)}] RESEARCH ONLY · NO TRADE · actionable=false",
        "[窗口] "
        f"ID={event.get('event_cluster_id', '--')} · "
        f"开始={format_local_time(event.get('window_start_ms'))} · "
        f"结算={format_local_time(event.get('target_settlement_ms'))} · "
        f"剩余={format_countdown(remaining_ms)}",
    ]
    for model_key, label in active_model_order(candidates):
        lines.append(format_model_row(model_key, label, candidates.get(model_key) or {}, now_ms))
    lines.extend(format_settlement(event))
    if not event.get("settlement"):
        settled_events = [
            value for value in events if value is not event and value.get("settlement")
        ]
        if settled_events:
            last_settled = max(
                settled_events, key=lambda value: int(value.get("window_start_ms", 0))
            )
            lines.extend(format_settlement(last_settled, "上次结算", "上次结果"))
    lines.extend(format_oos_metrics(report if isinstance(report, dict) else {}))
    updated_at_ms = int(state.get("updated_at_ms", 0) or 0)
    report_at_ms = int((report or {}).get("generated_at_ms", 0) or 0)
    live_status = "RUNNING" if updated_at_ms and now_ms - updated_at_ms <= 15_000 else "STALE"
    report_age = format_countdown(now_ms - report_at_ms) if report_at_ms else "--:--"
    lines.append(f"[健康] live_shadow={live_status} · OOS报告age={report_age}")
    lines.append("[安全] 研究观察 · 禁止交易 · actionable=false")
    return "\n".join(lines)


def main() -> int:
    parser = argparse.ArgumentParser(description="Render M2/M3 research-only dashboard")
    parser.add_argument("--mode", choices=("status", "events", "full"), default="status")
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--now-ms", type=int)
    args = parser.parse_args()
    state = read_json(args.state)
    report = read_json(args.report)
    if args.mode == "events":
        for key, line in lifecycle_events(state):
            print(f"{key}\t{line}")
    elif args.mode == "full":
        print(render_dashboard(state, report, args.now_ms))
    else:
        print(render_compact_status(state, args.now_ms))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
