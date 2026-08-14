#!/usr/bin/env python3
"""Emit compact, deduplicated lifecycle lines for standalone PathRisk OOS."""

from __future__ import annotations

import argparse
import json
from datetime import datetime, timedelta, timezone
from pathlib import Path


CHINA_TZ = timezone(timedelta(hours=8))
PHASES = (("seconds120", "120秒"), ("seconds180", "180秒"))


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


def _quantiles(value: dict) -> str:
    return f"{float(value.get('p50', 0.0)):.2f}/{float(value.get('p80', 0.0)):.2f}/{float(value.get('p95', 0.0)):.2f}"


def _prediction_line(label: str, phase: dict) -> str:
    distribution = (phase.get("prediction") or {}).get("distribution") or {}
    upper = distribution.get("upper_excursion") or {}
    lower = distribution.get("lower_excursion") or {}
    upper_time = distribution.get("upper_time") or {}
    lower_time = distribution.get("lower_time") or {}
    return (
        f"[路径预测 {label}] 极值上 P50/P80/P95={_quantiles(upper)}bps | "
        f"极值下={_quantiles(lower)}bps | "
        f"到达时间上={_quantiles(upper_time)}ms 下={_quantiles(lower_time)}ms | "
        f"首次显著路径 上/下/未触及="
        f"{float(distribution.get('first_upper_probability', 0.0)) * 100.0:.1f}%/"
        f"{float(distribution.get('first_lower_probability', 0.0)) * 100.0:.1f}%/"
        f"{float(distribution.get('neither_probability', 0.0)) * 100.0:.1f}% | "
        f"显著尺度={float(distribution.get('material_move_bps', 0.0)):.2f}bps"
    )


def _settlement_line(label: str, settlement: dict) -> str:
    return (
        f"[路径结算 {label}] 最大上行={float(settlement.get('max_up_bps', 0.0)):.2f}bps"
        f"@{int(settlement.get('max_up_offset_ms', 0))}ms | "
        f"最大下行={float(settlement.get('max_down_bps', 0.0)):.2f}bps"
        f"@{int(settlement.get('max_down_offset_ms', 0))}ms | "
        f"首次显著路径={settlement.get('first_material_side', '--')}"
    )


def lifecycle_events(state: dict) -> list[tuple[str, str]]:
    events = state.get("events") if isinstance(state, dict) else None
    if not events:
        return []
    event = max(events, key=lambda value: int(value.get("window_start_ms", 0)))
    window_id = str(event.get("window_id", "--"))
    window_start = int(event.get("window_start_ms", 0) or 0)
    target = int(event.get("target_settlement_ms", 0) or 0)
    records = [
        (
            f"window:{window_id}:{window_start}",
            f"[窗口开始] {format_local_time(window_start)}→{format_local_time(target)} | "
            f"路径预测=+120秒、+180秒 | 固定结算={format_local_time(target)}",
        )
    ]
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
        settlement = phase.get("settlement") or {}
        if settlement:
            settled_at = int(settlement.get("settled_at_ms", target) or target)
            records.append(
                (
                    f"settlement:{window_id}:{phase_key}:{settled_at}",
                    _settlement_line(label, settlement),
                )
            )
    return records


def unseen_events(records: list[tuple[str, str]], seen: set[str]) -> list[tuple[str, str]]:
    return [(key, line) for key, line in records if key not in seen]


def write_cursor(path: Path, keys: set[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_text(
        json.dumps({"schema_version": "path-risk-dashboard-cursor.v1", "seen": sorted(keys)[-2000:]}, ensure_ascii=False, indent=2),
        encoding="utf-8",
    )
    temporary.replace(path)


def main() -> int:
    parser = argparse.ArgumentParser(description="PathRisk compact lifecycle renderer")
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("--cursor", type=Path, required=True)
    args = parser.parse_args()
    state = read_json(args.state)
    cursor = read_json(args.cursor)
    seen = {str(value) for value in cursor.get("seen", [])}
    records = lifecycle_events(state)
    fresh = unseen_events(records, seen)
    for _, line in fresh:
        print(line, flush=True)
    seen.update(key for key, _ in records)
    write_cursor(args.cursor, seen)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
