#!/usr/bin/env python3
"""Render the Path Risk V2 Future OOS lifecycle without changing model state."""

from __future__ import annotations

import argparse
import csv
import json
import math
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path


CHINA_TZ = timezone(timedelta(hours=8))
WINDOW_MS = 600_000
PHASES = (("m2", "M2", 120_000), ("m3", "M3", 180_000))
CURSOR_SCHEMA_VERSION = "path-risk-v2-dashboard-cursor.v1"


def read_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {}
    return value if isinstance(value, dict) else {}


def read_feature_tape(path: Path) -> list[dict]:
    try:
        with path.open("r", encoding="utf-8", newline="") as source:
            rows = list(csv.DictReader(source))
    except (OSError, UnicodeError, csv.Error):
        return []
    records = []
    for row in rows:
        try:
            records.append(
                {
                    "record_id": str(row.get("record_id") or "--"),
                    "window_start_ms": int(row.get("window_start_ms") or 0),
                    "phase": str(row.get("phase") or ""),
                    "scheduled_observation_ms": int(
                        row.get("scheduled_observation_ms") or 0
                    ),
                    "target_settlement_ms": int(
                        row.get("target_settlement_ms") or 0
                    ),
                    "quality_status": str(row.get("quality_status") or "unknown"),
                    "blockers": json.loads(row.get("blockers_json") or "[]"),
                }
            )
        except (TypeError, ValueError, json.JSONDecodeError):
            continue
    return records


def format_local_time(timestamp_ms) -> str:
    try:
        current = datetime.fromtimestamp(int(timestamp_ms) / 1000.0, tz=CHINA_TZ)
    except (TypeError, ValueError, OSError, OverflowError):
        return "--"
    return current.strftime("%H:%M:%S")


def format_countdown(delta_ms) -> str:
    try:
        total_seconds = max(0, int(delta_ms) // 1000)
    except (TypeError, ValueError):
        return "--:--"
    minutes, seconds = divmod(total_seconds, 60)
    return f"{minutes:02d}:{seconds:02d}"


def aligned_window(now_ms: int) -> tuple[int, int]:
    start = int(now_ms) - (int(now_ms) % WINDOW_MS)
    return start, start + WINDOW_MS


def display_window(state: dict, now_ms: int) -> tuple[int, int]:
    start, _ = aligned_window(now_ms)
    cutoff = state.get("oos_start_ms", 0)
    if type(cutoff) is not int or cutoff < 0 or cutoff % WINDOW_MS:
        raise ValueError("invalid raw OOS first complete window")
    start = max(start, cutoff)
    return start, start + WINDOW_MS


def with_raw_identity(state: dict, identity: dict) -> dict:
    if identity.get("schema_version") != "ten_minute_path_risk_v2_future_oos_identity.v2":
        raise ValueError("missing or unsupported raw OOS identity")
    cutoff = identity.get("oos_start_ms")
    result = dict(state, oos_start_ms=cutoff)
    display_window(result, 0)
    return result


def heartbeat_event(
    state: dict, features: list[dict], now_ms: int | None = None
) -> tuple[str, str]:
    del features
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    start, target = display_window(state, now_ms)
    waiting = now_ms < start
    label = "等待首窗" if waiting else "窗口"
    countdown = (f"距窗口开始={format_countdown(start - now_ms)}" if waiting
                 else f"结算倒计时={format_countdown(target - now_ms)}")
    return (
        f"heartbeat:{start}:{now_ms // 60_000}",
        f"[{label}] {format_local_time(start)}→{format_local_time(target)} | "
        f"M2出数={format_local_time(start + 120_000)} | "
        f"M3出数={format_local_time(start + 180_000)} | "
        + countdown,
    )


def _quantiles(values) -> str:
    values = list(values or [])
    if len(values) != 3:
        return "--/--/--"
    return "/".join(f"{float(value):.2f}" for value in values)


def _path_quantiles(prediction: dict) -> tuple[list, list]:
    schema = prediction.get("schema_version")
    if schema == "ten_minute_path_risk_v2_live_prediction.v2":
        keys = ("upper_bps", "lower_bps")
    elif schema is None and all(key in prediction for key in (
        "raw_upper_bps", "raw_lower_bps", "calibrated_upper_bps", "calibrated_lower_bps"
    )):
        # V1 had no embedded version: only its complete legacy shape is accepted.
        # Historical displays retain their original meaning, not a V2 reinterpretation.
        keys = ("calibrated_upper_bps", "calibrated_lower_bps")
    else:
        raise ValueError(f"unsupported Path Risk prediction protocol: {schema!r}")
    values = tuple(prediction.get(key) for key in keys)
    for key, quantiles in zip(keys, values):
        if (not isinstance(quantiles, list) or len(quantiles) != 3
            or any(type(value) not in (int, float) or not math.isfinite(value) or value < 0
                   for value in quantiles)
            or quantiles != sorted(quantiles)):
            raise ValueError(f"invalid Path Risk {key}: expected ordered finite P50/P80/P95")
    return values


def _prediction_line(event: dict) -> str:
    prediction = event.get("prediction") or {}
    upper, lower = _path_quantiles(prediction)
    phase = str(prediction.get("phase") or "--").upper()
    regime = str(prediction.get("regime") or "--").upper()
    return (
        f"[路径预测 {phase}] 波动={regime} | "
        f"尺度={float(prediction.get('predicted_scale_bps', 0.0)):.2f}bps | "
        f"上冲P50/P80/P95={_quantiles(upper)}bps | "
        f"下探={_quantiles(lower)}bps"
    )


def _coverage_label(actual_up: float, actual_down: float, prediction: dict) -> str:
    upper, lower = _path_quantiles(prediction)
    upper_breached = actual_up > float(upper[1])
    lower_breached = actual_down > float(lower[1])
    if upper_breached and lower_breached:
        return "突破P80(上/下)"
    if upper_breached:
        return "突破P80(上)"
    if lower_breached:
        return "突破P80(下)"
    return "P80内"


def _settlement_phase_line(label: str, event: dict) -> str:
    prediction = event.get("prediction") or {}
    upper, lower = _path_quantiles(prediction)
    settlement = event.get("settlement") or {}
    actual_up = float(settlement.get("max_up_bps", 0.0))
    actual_down = float(settlement.get("max_down_bps", 0.0))
    return (
        f"  {label}预测 "
        f"上P50/P80/P95={_quantiles(upper)}bps | "
        f"下={_quantiles(lower)}bps | "
        f"结果={_coverage_label(actual_up, actual_down, prediction)}"
    )


def _settlement_comparison_line(window_start: int, phases: dict[str, dict]) -> str:
    m2 = phases["m2"]
    m3 = phases["m3"]
    m2_settlement = m2.get("settlement") or {}
    m3_settlement = m3.get("settlement") or {}
    actual_up = float(m2_settlement.get("max_up_bps", 0.0))
    actual_down = float(m2_settlement.get("max_down_bps", 0.0))
    return "\n".join(
        (
            f"[路径结算对比] {format_local_time(window_start)}→"
            f"{format_local_time(window_start + WINDOW_MS)} | "
            f"实际上冲/下探={actual_up:.2f}/{actual_down:.2f}bps",
            _settlement_phase_line("M2", m2),
            _settlement_phase_line("M3", m3),
            f"  结算延迟 M2={m2_settlement.get('settlement_lag_ms', '--')}ms · "
            f"M3={m3_settlement.get('settlement_lag_ms', '--')}ms",
        )
    )


def lifecycle_events(
    state: dict,
    report: dict,
    features: list[dict],
    now_ms: int | None = None,
) -> list[tuple[str, str]]:
    del report
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    current_start, current_target = display_window(state, now_ms)
    waiting = now_ms < current_start
    key_prefix = "window-preview" if waiting else "window"
    label = "窗口预告" if waiting else "窗口开始"
    records = [
        (
            f"{key_prefix}:{current_start}",
            f"[{label}] {format_local_time(current_start)}→"
            f"{format_local_time(current_target)} | "
            f"M2出数={format_local_time(current_start + 120_000)} | "
            f"M3出数={format_local_time(current_start + 180_000)}",
        )
    ]

    for feature in features:
        if (
            int(feature.get("window_start_ms", 0)) != current_start
            or str(feature.get("quality_status")) == "accepted"
        ):
            continue
        phase = str(feature.get("phase") or "--").upper()
        blockers = feature.get("blockers") or ["unknown"]
        reason = ",".join(str(value) for value in blockers)
        records.append(
            (
                f"rejected:{feature.get('record_id')}:{reason}",
                f"[路径预测 {phase}] 不可评估({reason})",
            )
        )

    events = state.get("events") if isinstance(state, dict) else None
    settled_by_window: dict[int, dict[str, dict]] = {}
    for event in events or []:
        prediction = event.get("prediction") or {}
        window_start = int(prediction.get("window_start_ms", 0) or 0)
        record_id = str(event.get("record_id") or prediction.get("event_cluster_id") or "--")
        records.append(
            (
                f"prediction:{record_id}:{event.get('predicted_at_ms', 0)}",
                _prediction_line(event),
            )
        )
        settlement = event.get("settlement") or {}
        phase = str(prediction.get("phase") or "").lower()
        if settlement and window_start and phase in {"m2", "m3"}:
            settled_by_window.setdefault(window_start, {})[phase] = event
        if window_start == current_start:
            continue

    for window_start, phases in settled_by_window.items():
        if "m2" not in phases or "m3" not in phases:
            continue
        m2_settlement = phases["m2"].get("settlement") or {}
        m3_settlement = phases["m3"].get("settlement") or {}
        records.append(
            (
                f"settlement-comparison:{window_start}:"
                f"{m2_settlement.get('settlement_time_ms', 0)}:"
                f"{m3_settlement.get('settlement_time_ms', 0)}",
                _settlement_comparison_line(window_start, phases),
            )
        )
    return records


def report_event(report: dict) -> tuple[str, str]:
    predictions = int(report.get("prediction_rows", 0) or 0)
    complete_rows = int(report.get("complete_rows", 0) or 0)
    complete_windows = int(report.get("complete_windows", 0) or 0)
    blockers = tuple(str(value) for value in report.get("blockers", []))
    identity = f"{predictions}:{complete_rows}:{complete_windows}:{','.join(blockers)}"
    return (
        f"report:{identity}",
        f"[验证进度] 预测={predictions} · 已结算={complete_rows} · "
        f"完整窗口={complete_windows}/1000 · 发布门禁="
        f"{'通过' if report.get('release_ready') else '未通过'} · 阻断={len(blockers)}项",
    )


def unseen_events(
    records: list[tuple[str, str]], seen: set[str]
) -> list[tuple[str, str]]:
    fresh = []
    for key, line in records:
        if key in seen:
            continue
        parts = key.split(":")
        if len(parts) == 4 and parts[0] == "settlement-comparison":
            window_start, m2_settlement, m3_settlement = parts[1:]
            legacy_keys = {
                f"settlement:path-v2:{window_start}:m2:{m2_settlement}",
                f"settlement:path-v2:{window_start}:m3:{m3_settlement}",
            }
            if legacy_keys.issubset(seen):
                continue
        fresh.append((key, line))
    return fresh


def write_cursor(path: Path, keys: set[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(
        json.dumps(
            {"schema_version": CURSOR_SCHEMA_VERSION, "seen": sorted(keys)[-4000:]},
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    temporary.replace(path)


def main() -> int:
    parser = argparse.ArgumentParser(description="Path Risk V2 compact lifecycle renderer")
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("--identity", type=Path)
    parser.add_argument("--report", type=Path, required=True)
    parser.add_argument("--feature-tape", type=Path, required=True)
    parser.add_argument("--cursor", type=Path, required=True)
    args = parser.parse_args()

    now_ms = int(time.time() * 1000)
    state = read_json(args.state)
    if args.identity is not None:
        state = with_raw_identity(state, read_json(args.identity))
    report = read_json(args.report)
    features = read_feature_tape(args.feature_tape)
    cursor = read_json(args.cursor)
    seen = {str(value) for value in cursor.get("seen", [])}
    records = lifecycle_events(state, report, features, now_ms=now_ms)
    records.append(report_event(report))
    records.append(heartbeat_event(state, features, now_ms=now_ms))

    if not cursor:
        current_start, _ = display_window(state, now_ms)
        records = [
            record
            for record in records
            if str(current_start) in record[0]
            or record[0].startswith("report:")
            or record[0].startswith("heartbeat:")
        ]
    fresh = unseen_events(records, seen)
    for _, line in fresh:
        print(line, flush=True)
    seen.update(key for key, _ in records)
    write_cursor(args.cursor, seen)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
