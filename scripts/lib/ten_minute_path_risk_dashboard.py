#!/usr/bin/env python3
"""Emit compact, deduplicated lifecycle lines for standalone PathRisk OOS."""

from __future__ import annotations

import argparse
import json
import time
from datetime import datetime, timedelta, timezone
from pathlib import Path


CHINA_TZ = timezone(timedelta(hours=8))
PHASES = (("seconds120", "120秒"), ("seconds180", "180秒"))
CURSOR_SCHEMA_VERSION = "path-risk-dashboard-cursor.v2"


def read_json(path: Path) -> dict:
    try:
        value = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, UnicodeError, json.JSONDecodeError):
        return {}
    return value if isinstance(value, dict) else {}


def format_local_time(timestamp_ms) -> str:
    try:
        value = int(timestamp_ms)
        return datetime.fromtimestamp(value / 1000.0, tz=CHINA_TZ).strftime("%H:%M:%S")
    except (TypeError, ValueError, OSError, OverflowError):
        return "--"


def format_countdown(delta_ms) -> str:
    try:
        total_seconds = max(0, int(delta_ms) // 1000)
    except (TypeError, ValueError):
        return "--:--"
    minutes, seconds = divmod(total_seconds, 60)
    return f"{minutes:02d}:{seconds:02d}"


def heartbeat_event(state: dict, now_ms: int | None = None) -> tuple[str, str] | None:
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return None
    now_ms = int(time.time() * 1000) if now_ms is None else int(now_ms)
    event = max(events, key=lambda value: int(value.get("window_start_ms", 0)))
    window_id = str(event.get("window_id", "--"))
    window_start = int(event.get("window_start_ms", 0) or 0)
    target = int(event.get("target_settlement_ms", 0) or 0)
    return (
        f"heartbeat:{window_id}:{now_ms // 60_000}",
        f"[窗口] {format_local_time(window_start)}→{format_local_time(target)} | "
        f"结算倒计时={format_countdown(target - now_ms)}",
    )


def _quantiles(value: dict) -> str:
    return f"{float(value.get('p50', 0.0)):.2f}/{float(value.get('p80', 0.0)):.2f}/{float(value.get('p95', 0.0)):.2f}"


def _prediction_line(label: str, phase: dict) -> str:
    distribution = (phase.get("prediction") or {}).get("distribution") or {}
    upper = distribution.get("upper_excursion") or {}
    lower = distribution.get("lower_excursion") or {}
    upper_time = distribution.get("upper_time") or {}
    lower_time = distribution.get("lower_time") or {}
    return (
        f"[路径预测 {label}] 极值带 上P50/P80/P95={_quantiles(upper)}bps | "
        f"下={_quantiles(lower)}bps | "
        f"中位到达 上={float(upper_time.get('p50', 0.0)) / 1000.0:.0f}s "
        f"下={float(lower_time.get('p50', 0.0)) / 1000.0:.0f}s | "
        f"显著尺度={float(distribution.get('material_move_bps', 0.0)):.2f}bps"
    )


def _coverage_bucket(actual, quantiles: dict) -> str:
    actual = float(actual)
    for name in ("p50", "p80", "p95"):
        if actual <= float(quantiles.get(name, 0.0)):
            return f"{name.upper()}内"
    return "P95外"


def _p80_coverage_label(max_up: float, max_down: float, distribution: dict) -> str:
    upper_p80 = float((distribution.get("upper_excursion") or {}).get("p80", 0.0))
    lower_p80 = float((distribution.get("lower_excursion") or {}).get("p80", 0.0))
    upper_breached = max_up > upper_p80
    lower_breached = max_down > lower_p80
    if not upper_breached and not lower_breached:
        return "P80内"
    if upper_breached and lower_breached:
        return "突破P80(上/下)"
    return "突破P80(上)" if upper_breached else "突破P80(下)"


def _combined_settlement_line(event: dict) -> str:
    parts = []
    phases = event.get("phases") or {}
    for phase_key, label in PHASES:
        phase = phases.get(phase_key) or {}
        settlement = phase.get("settlement") or {}
        if not settlement:
            parts.append(f"{label}=不可评估({phase.get('reason') or 'unknown'})")
            continue
        distribution = (phase.get("prediction") or {}).get("distribution") or {}
        max_up = float(settlement.get("max_up_bps", 0.0))
        max_down = float(settlement.get("max_down_bps", 0.0))
        coverage_label = _p80_coverage_label(max_up, max_down, distribution)
        upper_bucket = _coverage_bucket(max_up, distribution.get("upper_excursion") or {})
        lower_bucket = _coverage_bucket(max_down, distribution.get("lower_excursion") or {})
        parts.append(
            f"{label}={coverage_label} | 实际上/下={max_up:.2f}/{max_down:.2f}bps | "
            f"分档={upper_bucket}/{lower_bucket}"
        )
    return "[路径覆盖结算] " + " || ".join(parts)


def _event_is_terminal(event: dict) -> bool:
    phases = event.get("phases") or {}
    for phase_key, _ in PHASES:
        phase = phases.get(phase_key) or {}
        if not phase.get("settlement") and phase.get("lifecycle") != "not_evaluable":
            return False
    return True


def lifecycle_events(state: dict) -> list[tuple[str, str]]:
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return []
    records = []
    for event in sorted(events, key=lambda value: int(value.get("window_start_ms", 0))):
        window_id = str(event.get("window_id", "--"))
        window_start = int(event.get("window_start_ms", 0) or 0)
        target = int(event.get("target_settlement_ms", 0) or 0)
        records.append(
            (
                f"window:{window_id}:{window_start}",
                f"[窗口开始] {format_local_time(window_start)}→{format_local_time(target)} | "
                f"路径预测=+120秒、+180秒 | 固定结算={format_local_time(target)}",
            )
        )
        phases = event.get("phases") or {}
        for phase_key, label in PHASES:
            phase = phases.get(phase_key) or {}
            prediction = phase.get("prediction") or {}
            if prediction:
                predicted_at = int(prediction.get("predicted_at_ms", 0) or 0)
                records.append(
                    (
                        f"prediction:{window_id}:{phase_key}:{predicted_at}",
                        _prediction_line(label, phase),
                    )
                )
        if _event_is_terminal(event):
            records.append(
                (
                    f"settlement:{window_id}",
                    _combined_settlement_line(event),
                )
            )
    return records


def unseen_events(records: list[tuple[str, str]], seen: set[str]) -> list[tuple[str, str]]:
    return [(key, line) for key, line in records if key not in seen]


def _record_belongs_to_window(key: str, window_id: str) -> bool:
    return (
        key.startswith(f"window:{window_id}:")
        or key.startswith(f"prediction:{window_id}:")
        or key == f"settlement:{window_id}"
        or key.startswith(f"heartbeat:{window_id}:")
    )


def select_fresh_records(
    records: list[tuple[str, str]], cursor: dict, latest_window_id: str
) -> tuple[list[tuple[str, str]], set[str]]:
    seen = {str(value) for value in cursor.get("seen", [])}
    if cursor.get("schema_version") == CURSOR_SCHEMA_VERSION:
        fresh = unseen_events(records, seen)
    elif cursor:
        fresh = [
            (key, line)
            for key, line in unseen_events(records, seen)
            if key.startswith(f"heartbeat:{latest_window_id}:")
        ]
    else:
        fresh = [
            (key, line)
            for key, line in records
            if _record_belongs_to_window(key, latest_window_id)
        ]
    seen.update(key for key, _ in records)
    return fresh, seen


def write_cursor(path: Path, keys: set[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(
        json.dumps(
            {"schema_version": CURSOR_SCHEMA_VERSION, "seen": sorted(keys)[-2000:]},
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    temporary.replace(path)


def main() -> int:
    parser = argparse.ArgumentParser(description="PathRisk compact lifecycle renderer")
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("--cursor", type=Path, required=True)
    args = parser.parse_args()
    state = read_json(args.state)
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return 0
    cursor = read_json(args.cursor)
    records = lifecycle_events(state)
    heartbeat = heartbeat_event(state)
    if heartbeat is not None:
        records.append(heartbeat)
    latest = max(events, key=lambda value: int(value.get("window_start_ms", 0)))
    latest_window_id = str(latest.get("window_id", "--"))
    fresh, seen = select_fresh_records(records, cursor, latest_window_id)
    for _, line in fresh:
        print(line, flush=True)
    write_cursor(args.cursor, seen)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
