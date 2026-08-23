#!/usr/bin/env python3
"""Build an isolated causal ten-minute replay from Binance Vision archives."""

from __future__ import annotations

import argparse
import csv
import hashlib
import os
import pathlib
import sys
import urllib.request
from datetime import date, datetime, timedelta, timezone


ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

import binance_vision_replay as replay  # noqa: E402


BASE_URL = "https://data.binance.vision/data/futures/um/daily"


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description=(
            "Build an immutable M2/M3 paired replay dataset. Dates are inclusive UTC; "
            "the live ledger is read-only and used only for overlap auditing."
        )
    )
    parser.add_argument("--start", required=True, help="first UTC date, YYYY-MM-DD")
    parser.add_argument("--end", required=True, help="last UTC date, YYYY-MM-DD")
    parser.add_argument("--symbol", default="BTCUSDT")
    parser.add_argument("--archive-dir", required=True, type=pathlib.Path)
    parser.add_argument("--live-ledger", required=True, type=pathlib.Path)
    parser.add_argument("--output-dir", required=True, type=pathlib.Path)
    parser.add_argument("--minimum-common-events", type=int, default=25)
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    start_day = date.fromisoformat(args.start)
    end_day = date.fromisoformat(args.end)
    if start_day > end_day:
        raise SystemExit("--start must not be after --end")
    if args.minimum_common_events < 1:
        raise SystemExit("--minimum-common-events must be positive")
    if args.output_dir.exists():
        raise SystemExit(f"artifact output already exists: {args.output_dir}")
    if not args.live_ledger.is_file():
        raise SystemExit(f"live feature ledger does not exist: {args.live_ledger}")

    range_start_ms = utc_midnight_ms(start_day)
    range_end_ms = utc_midnight_ms(end_day + timedelta(days=1))
    input_days = date_range(start_day - timedelta(days=1), end_day + timedelta(days=1))
    trades: list[replay.AggregateTrade] = []
    klines: list[replay.Kline] = []
    archives = []
    for day in input_days:
        for kind in ("aggTrades", "klines"):
            url, path = archive_location(args.archive_dir, args.symbol, kind, day)
            data, checksum = load_verified_archive(url, path)
            archives.append(
                {
                    "kind": kind,
                    "date": day.isoformat(),
                    "url": url,
                    "path": str(path),
                    "sha256": checksum,
                    "bytes": len(data),
                }
            )
            if kind == "aggTrades":
                trades.extend(replay.parse_replay_agg_trade_zip(data))
            else:
                klines.extend(replay.parse_kline_rows(replay.zip_csv_rows(data)))
        print(f"[归档] {day.isoformat()} 已校验并载入", flush=True)

    events, rejections = replay.reconstruct_ten_minute_events(
        trades, klines, range_start_ms, range_end_ms
    )
    with args.live_ledger.open(newline="", encoding="utf-8") as handle:
        live_rows = list(csv.DictReader(handle))
    audit = replay.audit_live_overlap(
        events, live_rows, minimum_common_events=args.minimum_common_events
    )
    manifest_fields = {
        "symbol": args.symbol,
        "range_start": start_day.isoformat(),
        "range_end": end_day.isoformat(),
        "range_start_ms": range_start_ms,
        "range_end_ms": range_end_ms,
        "candidate_windows": (range_end_ms - range_start_ms) // 600_000,
        "rejections": rejections,
        "archives": archives,
        "live_ledger": str(args.live_ledger),
        "live_ledger_sha256": file_sha256(args.live_ledger),
    }
    payloads = replay.build_artifact_payloads(events, manifest_fields, audit)
    replay.write_artifact_directory(args.output_dir, payloads)
    print(
        f"[完成] 接纳事件={len(events)} · 完整重叠={audit['complete_common_events']} · "
        f"阻断={','.join(audit['hard_blockers']) or '无'}"
    )
    print(f"[输出] {args.output_dir}")
    return 0 if audit["eligible_for_expansion"] else 2


def utc_midnight_ms(day: date) -> int:
    return int(datetime(day.year, day.month, day.day, tzinfo=timezone.utc).timestamp() * 1000)


def date_range(start: date, end: date) -> list[date]:
    return [start + timedelta(days=index) for index in range((end - start).days + 1)]


def archive_location(
    root: pathlib.Path, symbol: str, kind: str, day: date
) -> tuple[str, pathlib.Path]:
    stamp = day.isoformat()
    if kind == "klines":
        filename = f"{symbol}-1m-{stamp}.zip"
        relative = pathlib.Path("klines") / symbol / "1m" / filename
        url = f"{BASE_URL}/klines/{symbol}/1m/{filename}"
    else:
        filename = f"{symbol}-aggTrades-{stamp}.zip"
        relative = pathlib.Path("aggTrades") / symbol / filename
        url = f"{BASE_URL}/aggTrades/{symbol}/{filename}"
    return url, root / relative


def load_verified_archive(url: str, path: pathlib.Path) -> tuple[bytes, str]:
    checksum_path = path.with_suffix(path.suffix + ".CHECKSUM")
    checksum_text = (
        checksum_path.read_text(encoding="utf-8")
        if checksum_path.exists()
        else download_bytes(f"{url}.CHECKSUM").decode("utf-8")
    )
    if path.exists():
        data = path.read_bytes()
    else:
        data = download_bytes(url)
    checksum = replay.verify_checksum(data, checksum_text)
    if not path.exists():
        path.parent.mkdir(parents=True, exist_ok=True)
        temporary = path.with_name(f".{path.name}.part-{os.getpid()}")
        temporary.write_bytes(data)
        os.replace(temporary, path)
    if not checksum_path.exists():
        checksum_path.write_text(checksum_text, encoding="utf-8")
    return data, checksum


def download_bytes(url: str) -> bytes:
    request = urllib.request.Request(url, headers={"User-Agent": "trading-system-research/1"})
    with urllib.request.urlopen(request, timeout=90) as response:
        return response.read()


def file_sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


if __name__ == "__main__":
    raise SystemExit(main())
