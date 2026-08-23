#!/usr/bin/env python3
"""Render the M4 future-OOS lifecycle as a compact research-only stream."""

from __future__ import annotations

import argparse
import json
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path


CHINA_TZ = timezone(timedelta(hours=8))
LIVE_HEALTH_MAX_AGE_MS = 15_000


def read_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {}
    return value if isinstance(value, dict) else {}


def format_local_time(timestamp_ms) -> str:
    try:
        current = datetime.fromtimestamp(int(timestamp_ms) / 1000.0, tz=CHINA_TZ)
    except (TypeError, ValueError, OSError, OverflowError):
        return "--"
    return current.strftime("%H:%M:%S")


def format_local_datetime(timestamp_ms) -> str:
    try:
        current = datetime.fromtimestamp(int(timestamp_ms) / 1000.0, tz=CHINA_TZ)
    except (TypeError, ValueError, OSError, OverflowError):
        return "--"
    return current.strftime("%Y-%m-%d %H:%M:%S")


def format_countdown(delta_ms) -> str:
    try:
        total_seconds = max(0, int(delta_ms) // 1000)
    except (TypeError, ValueError):
        return "--:--"
    minutes, seconds = divmod(total_seconds, 60)
    return f"{minutes:02d}:{seconds:02d}"


def _source_events(source_state: dict) -> dict[str, dict]:
    events = source_state.get("events") if isinstance(source_state, dict) else None
    return {
        str(event.get("event_cluster_id")): event
        for event in events or []
        if event.get("event_cluster_id") is not None
    }


def _m4_events(m4_state: dict) -> dict[str, dict[str, dict]]:
    grouped: dict[str, dict[str, dict]] = {}
    events = m4_state.get("events") if isinstance(m4_state, dict) else None
    for row in events or []:
        event_id = str(row.get("event_cluster_id", ""))
        phase = str(row.get("phase", "")).lower()
        if event_id and phase in {"m2", "m3"}:
            grouped.setdefault(event_id, {})[phase] = row
    return grouped


def _window_values(event_rows: dict[str, dict], source_event: dict) -> tuple[int, int]:
    fallback_row = next(iter(event_rows.values()), {})
    target = int(source_event.get("target_settlement_ms") or fallback_row.get("target_settlement_ms") or 0)
    start = int(source_event.get("window_start_ms") or target - 600_000)
    return start, target


def _scheduled_time(source_event: dict, candidate: str, fallback: int) -> int:
    candidates = source_event.get("candidates") or {}
    value = (candidates.get(candidate) or {}).get("scheduled_observation_ms")
    return int(value if value is not None else fallback)


def _phase_text(label: str, row: dict | None) -> str:
    if not row:
        return f"{label}=WAIT"
    up_probability = float(row.get("up_probability", 0.5))
    if up_probability >= 0.5:
        return f"{label}=UP {up_probability * 100.0:.1f}%"
    return f"{label}=DOWN {(1.0 - up_probability) * 100.0:.1f}%"


def _direction(row: dict) -> str:
    return "UP" if float(row.get("up_probability", 0.5)) >= 0.5 else "DOWN"


def render_compact_status(
    m4_state: dict, source_state: dict, now_ms: int | None = None
) -> str:
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    grouped = _m4_events(m4_state)
    sources = _source_events(source_state)
    updated_at_ms = int(source_state.get("updated_at_ms", 0) or 0)
    latest_source_target_ms = max(
        (
            int(event.get("target_settlement_ms", 0) or 0)
            for event in sources.values()
        ),
        default=0,
    )
    source_is_live = bool(
        updated_at_ms and 0 <= now_ms - updated_at_ms <= LIVE_HEALTH_MAX_AGE_MS
        and latest_source_target_ms >= now_ms
    )
    if not source_is_live:
        window_line = (
            f"[窗口] 上游已停更 · 最后更新={format_local_datetime(updated_at_ms)}"
            if updated_at_ms
            else "[窗口] 上游状态不可用"
        )
    elif sources:
        event_id, source_event = max(
            sources.items(),
            key=lambda item: int(item[1].get("target_settlement_ms", 0) or 0),
        )
        start, target = _window_values(grouped.get(event_id) or {}, source_event)
        window_line = (
            f"[窗口] {format_local_time(start)}→{format_local_time(target)} | "
            f"结算倒计时={format_countdown(target - now_ms)}"
        )
    elif not grouped:
        window_line = "[窗口] 等待后台首次出数"
    else:
        event_id, rows = max(
            grouped.items(),
            key=lambda item: max(
                int(row.get("target_settlement_ms", 0)) for row in item[1].values()
            ),
        )
        start, target = _window_values(rows, sources.get(event_id) or {})
        window_line = (
            f"[窗口] {format_local_time(start)}→{format_local_time(target)} | "
            f"结算倒计时={format_countdown(target - now_ms)}"
        )
    live_status = "RUNNING" if source_is_live else "STALE"
    return "\n".join(
        [
            window_line,
            f"[状态] live_shadow={live_status} | RESEARCH ONLY | NO TRADE",
        ]
    )


def _settlement_line(event_id: str, rows: dict[str, dict], source_event: dict):
    settlement = source_event.get("settlement") or {}
    if not settlement or not all(
        rows.get(phase, {}).get("actual_up") is not None for phase in ("m2", "m3")
    ):
        return None
    outcome = str(settlement.get("outcome") or "--").upper()
    actual = "UP" if outcome == "UP" else "DOWN"
    parts = [f"[结果结算] 实际={actual}"]
    for phase, label in (("m2", "M2头"), ("m3", "M3头")):
        result = "HIT" if _direction(rows[phase]) == actual else "MISS"
        parts.append(f"{label}={result}")
    parts.append(f"lag={settlement.get('lag_ms', '--')}ms")
    settlement_time_ms = int(settlement.get("settlement_time_ms", 0) or 0)
    return (
        f"settlement:{event_id}:{settlement_time_ms}",
        " | ".join(parts),
    )


def lifecycle_events(m4_state: dict, source_state: dict) -> list[tuple[str, str]]:
    sources = _source_events(source_state)
    grouped = _m4_events(m4_state)
    records: list[tuple[str, str]] = []
    event_ids = set(sources) | set(grouped)
    ordered = sorted(
        event_ids,
        key=lambda event_id: _window_values(
            grouped.get(event_id) or {}, sources.get(event_id) or {}
        )[1],
    )
    for event_id in ordered:
        rows = grouped.get(event_id) or {}
        source_event = sources.get(event_id) or {}
        start, target = _window_values(rows, source_event)
        m2_scheduled = _scheduled_time(
            source_event, "m2_z_momentum.v2", target - 480_000
        )
        m3_scheduled = _scheduled_time(
            source_event, "m3_distance_shadow.v2", target - 420_000
        )
        records.append(
            (
                f"window:{event_id}:{start}",
                f"[窗口开始] {format_local_time(start)}→{format_local_time(target)} | "
                f"M2出数={format_local_time(m2_scheduled)} | "
                f"M3出数={format_local_time(m3_scheduled)}",
            )
        )

        m2 = rows.get("m2")
        m3 = rows.get("m3")
        if m2:
            records.append(
                (
                    f"prediction-start:{event_id}:{int(m2.get('predicted_at_ms', 0) or 0)}",
                    f"[M4预测] {_phase_text('M2头', m2)} | {_phase_text('M3头', None)}",
                )
            )
        if m2 and m3:
            m2_direction = _direction(m2)
            m3_direction = _direction(m3)
            transition = (
                f"保持{m2_direction}"
                if m2_direction == m3_direction
                else f"{m2_direction}→{m3_direction}"
            )
            records.append(
                (
                    "prediction-complete:"
                    f"{event_id}:{int(m2.get('predicted_at_ms', 0) or 0)}:"
                    f"{int(m3.get('predicted_at_ms', 0) or 0)}",
                    f"[M4预测完成] {_phase_text('M2头', m2)} | "
                    f"{_phase_text('M3头', m3)} | 阶段变化={transition}",
                )
            )
            settlement = _settlement_line(event_id, rows, source_event)
            if settlement:
                records.append(settlement)
    return records


def main() -> int:
    parser = argparse.ArgumentParser(description="Render M4 future-OOS live dashboard")
    parser.add_argument("--mode", choices=("status", "events"), default="status")
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--source-state", required=True, type=Path)
    parser.add_argument("--now-ms", type=int)
    args = parser.parse_args()

    m4_state = read_json(args.state)
    source_state = read_json(args.source_state)
    if args.mode == "events":
        for key, line in lifecycle_events(m4_state, source_state):
            print(f"{key}\t{line}")
    else:
        print(render_compact_status(m4_state, source_state, args.now_ms))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
