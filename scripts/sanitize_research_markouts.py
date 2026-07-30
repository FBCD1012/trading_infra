#!/usr/bin/env python3
"""Archive and remove untimely or malformed formal research markouts."""

from __future__ import annotations

import argparse
import csv
import os
import subprocess
import tarfile
from datetime import datetime, timezone
from pathlib import Path


DEFAULT_FILES = (
    Path("logs/alpha_context_markouts_v4.csv"),
    Path("logs/microstructure_markouts_v4.csv"),
)


def trading_system_is_running() -> bool:
    result = subprocess.run(
        ["pgrep", "-f", "target/(debug|release)/(trading_system|trading-system)"],
        check=False,
        capture_output=True,
        text=True,
    )
    return result.returncode == 0 and bool(result.stdout.strip())


def parse_timestamp(value: str) -> datetime | None:
    try:
        parsed = datetime.fromisoformat(value.strip().replace("Z", "+00:00"))
    except (TypeError, ValueError):
        return None
    if parsed.tzinfo is None:
        parsed = parsed.replace(tzinfo=timezone.utc)
    return parsed


def valid_row(row: dict[str, str | None], max_lag_ms: int) -> bool:
    sample_time = parse_timestamp(row.get("sample_time") or "")
    if sample_time is None or sample_time.year < 2020:
        return False
    try:
        lag_ms = int(row.get("markout_lag_ms") or "")
    except ValueError:
        return False
    return 0 <= lag_ms <= max_lag_ms and None not in row


def sanitize_csv(path: Path, max_lag_ms: int) -> tuple[int, int]:
    temp_path = path.with_name(f".{path.name}.sanitize.tmp")
    with path.open("r", encoding="utf-8", newline="") as source:
        reader = csv.DictReader(source)
        if not reader.fieldnames:
            raise ValueError(f"missing CSV header: {path}")
        if "sample_time" not in reader.fieldnames or "markout_lag_ms" not in reader.fieldnames:
            raise ValueError(f"missing markout timeliness columns: {path}")
        kept = 0
        dropped = 0
        with temp_path.open("w", encoding="utf-8", newline="") as target:
            writer = csv.DictWriter(target, fieldnames=reader.fieldnames, lineterminator="\n")
            writer.writeheader()
            for row in reader:
                if valid_row(row, max_lag_ms):
                    writer.writerow(row)
                    kept += 1
                else:
                    dropped += 1
            target.flush()
            os.fsync(target.fileno())
    os.replace(temp_path, path)
    return kept, dropped


def archive_inputs(paths: list[Path], archive_dir: Path) -> Path:
    archive_dir.mkdir(parents=True, exist_ok=True)
    timestamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    archive_path = archive_dir / f"research_markouts_before_sanitize_{timestamp}.tar.gz"
    with tarfile.open(archive_path, "w:gz") as archive:
        for path in paths:
            if path.exists():
                archive.add(path, arcname=str(path))
    with tarfile.open(archive_path, "r:gz") as archive:
        archive.getmembers()
    return archive_path


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--max-lag-ms", type=int, default=5_000)
    parser.add_argument("--archive-dir", type=Path, default=Path("artifacts/runtime_resets"))
    parser.add_argument("--allow-running", action="store_true")
    parser.add_argument("--keep-pending", action="store_true")
    parser.add_argument("paths", nargs="*", type=Path, default=list(DEFAULT_FILES))
    args = parser.parse_args()

    if args.max_lag_ms < 0:
        parser.error("--max-lag-ms must be non-negative")
    if not args.allow_running and trading_system_is_running():
        raise SystemExit("trading_system is running; stop it before sanitizing research data")

    csv_paths = [path for path in args.paths if path.exists()]
    if not csv_paths:
        raise SystemExit("no research markout CSV files found")
    pending_paths = [Path(f"{path}.pending.json") for path in csv_paths]
    archive_path = archive_inputs(csv_paths + pending_paths, args.archive_dir)
    print(f"[archive] {archive_path}")

    for path in csv_paths:
        kept, dropped = sanitize_csv(path, args.max_lag_ms)
        print(f"[sanitize] {path}: kept={kept} dropped={dropped}")
    if not args.keep_pending:
        for path in pending_paths:
            if path.exists():
                path.unlink()
                print(f"[pending] removed {path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
