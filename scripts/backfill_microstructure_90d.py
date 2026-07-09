#!/usr/bin/env python3
"""Build a compact 1m historical microstructure cache from Binance archives.

The output keeps source coverage explicit. Missing liquidation or depth data is
serialized as null and is never converted to a zero observation.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import io
import json
import ssl
import sys
import time
import urllib.error
import urllib.request
import zipfile
from concurrent.futures import ThreadPoolExecutor, as_completed
from datetime import date, datetime, timedelta, timezone
from pathlib import Path


BASE_URL = "https://data.binance.vision/data/futures/um/daily"
DEFAULT_ARCHIVE_DIR = Path(".cache/binance_public/futures/um/daily")
DEFAULT_OUTPUT = Path(".cache/research/microstructure_BTCUSDT_1m_90d.jsonl")


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Backfill 90 days of minute microstructure research data."
    )
    parser.add_argument("--symbol", default="BTCUSDT")
    parser.add_argument("--days", type=int, default=90)
    parser.add_argument("--start", default=None, help="UTC YYYY-MM-DD")
    parser.add_argument("--end", default=None, help="UTC YYYY-MM-DD; default yesterday")
    parser.add_argument("--jobs", type=int, default=4)
    parser.add_argument("--archive-dir", type=Path, default=DEFAULT_ARCHIVE_DIR)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument(
        "--liquidation-tape",
        type=Path,
        default=Path("logs/alpha_event_liquidity_tape_microstructure_v2.csv"),
    )
    parser.add_argument("--refresh", action="store_true")
    parser.add_argument("--insecure-tls", action="store_true")
    return parser.parse_args()


def floor_minute(ts_ms: int) -> int:
    return ts_ms - ts_ms % 60_000


def parse_timestamp_ms(value: str) -> int:
    value = value.strip()
    try:
        numeric = int(float(value))
        if numeric > 10_000_000_000_000:
            numeric //= 1_000
        return numeric
    except ValueError:
        parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
        if parsed.tzinfo is None:
            parsed = parsed.replace(tzinfo=timezone.utc)
        return int(parsed.timestamp() * 1000)


def parse_kline_rows(rows: list[list[str]]) -> dict[int, dict]:
    result: dict[int, dict] = {}
    for row in rows:
        if len(row) < 11 or row[0] in {"open_time", "Open time"}:
            continue
        ts = floor_minute(parse_timestamp_ms(row[0]))
        total = float(row[5])
        buy = float(row[9])
        sell = max(total - buy, 0.0)
        result[ts] = {
            "taker_buy_base": buy,
            "taker_sell_base": sell,
            "cvd_delta_base": buy - sell,
        }
    return result


def parse_metrics_rows(rows: list[list[str]]) -> dict[int, float]:
    if not rows:
        return {}
    header = {name.strip().lower(): index for index, name in enumerate(rows[0])}
    has_header = "create_time" in header or "timestamp" in header
    time_index = header.get("create_time", header.get("timestamp", 0))
    oi_index = header.get("sum_open_interest", 2)
    result: dict[int, float] = {}
    for row in rows[1:] if has_header else rows:
        if len(row) <= max(time_index, oi_index):
            continue
        result[floor_minute(parse_timestamp_ms(row[time_index]))] = float(row[oi_index])
    return result


def parse_book_depth_rows(rows: list[list[str]]) -> dict[int, dict]:
    if not rows:
        return {}
    header = {name.strip().lower(): index for index, name in enumerate(rows[0])}
    has_header = "timestamp" in header or "time" in header
    time_index = header.get("timestamp", header.get("time", 0))
    percentage_index = header.get("percentage", 1)
    notional_index = header.get("notional", 3)
    snapshots: dict[int, dict] = {}
    for row in rows[1:] if has_header else rows:
        if len(row) <= max(time_index, percentage_index, notional_index):
            continue
        raw_ts = parse_timestamp_ms(row[time_index])
        percentage = float(row[percentage_index])
        if abs(abs(percentage) - 0.20) > 1e-9:
            continue
        notional = abs(float(row[notional_index]))
        snapshot = snapshots.setdefault(raw_ts, {"bid": None, "ask": None})
        if percentage < 0:
            snapshot["bid"] = notional
        elif percentage > 0:
            snapshot["ask"] = notional
    buckets: dict[int, dict] = {}
    for raw_ts, snapshot in snapshots.items():
        if snapshot["bid"] is None or snapshot["ask"] is None:
            continue
        minute = floor_minute(raw_ts)
        bucket = buckets.setdefault(minute, {"bid": 0.0, "ask": 0.0, "samples": 0})
        bucket["bid"] += snapshot["bid"]
        bucket["ask"] += snapshot["ask"]
        bucket["samples"] += 1
    result = {}
    for ts, bucket in buckets.items():
        bid = bucket["bid"] / bucket["samples"]
        ask = bucket["ask"] / bucket["samples"]
        total = bid + ask
        result[ts] = {
            "bid_depth_notional": bid,
            "ask_depth_notional": ask,
            "depth_imbalance": (
                (bid - ask) / total if total > 0 else 0.0
            ),
            "depth_samples": bucket["samples"],
        }
    return result


def zip_csv_rows(data: bytes) -> list[list[str]]:
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        names = [name for name in archive.namelist() if name.lower().endswith(".csv")]
        if not names:
            return []
        with archive.open(names[0]) as raw:
            text = io.TextIOWrapper(raw, encoding="utf-8", newline="")
            return list(csv.reader(text))


def archive_name(symbol: str, kind: str, day: date) -> str:
    stamp = day.strftime("%Y-%m-%d")
    interval = "-1m" if kind == "klines" else ""
    return f"{symbol}{interval}-{stamp}.zip" if kind == "klines" else f"{symbol}-{kind}-{stamp}.zip"


def archive_url(symbol: str, kind: str, day: date) -> str:
    filename = archive_name(symbol, kind, day)
    if kind == "klines":
        return f"{BASE_URL}/klines/{symbol}/1m/{filename}"
    return f"{BASE_URL}/{kind}/{symbol}/{filename}"


def archive_path(root: Path, symbol: str, kind: str, day: date) -> Path:
    filename = archive_name(symbol, kind, day)
    if kind == "klines":
        return root / "klines" / symbol / "1m" / filename
    return root / kind / symbol / filename


def ssl_context(insecure: bool):
    return ssl._create_unverified_context() if insecure else None


def download(url: str, path: Path, refresh: bool, insecure: bool) -> bytes | None:
    if path.exists() and not refresh:
        return path.read_bytes()
    path.parent.mkdir(parents=True, exist_ok=True)
    last_error: Exception | None = None
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=60, context=ssl_context(insecure)) as response:
                data = response.read()
            path.write_bytes(data)
            verify_checksum_if_available(url, path, data, insecure)
            return data
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return None
            last_error = error
        except urllib.error.URLError as error:
            if not insecure and isinstance(error.reason, ssl.SSLCertVerificationError):
                print(
                    "[warn] local Python CA store rejected Binance certificate; "
                    "retrying with archive checksum verification",
                    file=sys.stderr,
                )
                return download(url, path, refresh, True)
            last_error = error
        except TimeoutError as error:
            last_error = error
        if attempt < 3:
            time.sleep(min(2**attempt, 4))
    raise RuntimeError(f"download failed: {url}: {last_error}")


def verify_checksum_if_available(url: str, path: Path, data: bytes, insecure: bool) -> None:
    try:
        with urllib.request.urlopen(
            f"{url}.CHECKSUM", timeout=20, context=ssl_context(insecure)
        ) as response:
            expected = response.read().decode("utf-8").strip().split()[0]
    except (urllib.error.HTTPError, urllib.error.URLError, TimeoutError, IndexError):
        return
    actual = hashlib.sha256(data).hexdigest()
    if actual != expected:
        path.unlink(missing_ok=True)
        raise RuntimeError(f"checksum mismatch for {path}")


def load_liquidation_tape(path: Path) -> dict[int, dict]:
    if not path.exists():
        return {}
    result: dict[int, dict] = {}
    with path.open(newline="", encoding="utf-8") as handle:
        for row in csv.DictReader(handle):
            try:
                signal_ts = int(row["event_id"].split(":", 1)[0])
                point_ts = signal_ts + int(row["relative_sec"]) * 1000
                minute = floor_minute(point_ts)
                result[minute] = {
                    "long_liquidation_10m_usdt": float(row["liq_long_10m"]),
                    "short_liquidation_10m_usdt": float(row["liq_short_10m"]),
                    "liquidation_events_10m": int(float(row["liq_events_10m"])),
                }
            except (KeyError, TypeError, ValueError):
                continue
    return result


def fetch_day(args: tuple[str, date, Path, bool, bool]) -> tuple[date, dict, dict, dict]:
    symbol, day, root, refresh, insecure = args
    parsed = []
    for kind, parser in (
        ("klines", parse_kline_rows),
        ("metrics", parse_metrics_rows),
        ("bookDepth", parse_book_depth_rows),
    ):
        data = download(
            archive_url(symbol, kind, day),
            archive_path(root, symbol, kind, day),
            refresh,
            insecure,
        )
        parsed.append(parser(zip_csv_rows(data)) if data else {})
    return day, parsed[0], parsed[1], parsed[2]


def date_range(start: date, end: date) -> list[date]:
    return [start + timedelta(days=index) for index in range((end - start).days + 1)]


def merge_records(
    cvd: dict[int, dict],
    oi: dict[int, float],
    depth: dict[int, dict],
    liquidation: dict[int, dict],
) -> list[dict]:
    oi_points = sorted(oi.items())
    oi_index = 0
    latest_oi: tuple[int, float] | None = None
    previous_oi: float | None = None
    result = []
    for ts in sorted(cvd):
        while oi_index < len(oi_points) and oi_points[oi_index][0] <= ts:
            previous_oi = latest_oi[1] if latest_oi else None
            latest_oi = oi_points[oi_index]
            oi_index += 1
        oi_fresh = latest_oi is not None and ts - latest_oi[0] <= 10 * 60_000
        oi_value = latest_oi[1] if oi_fresh else None
        oi_change = (
            oi_value - previous_oi
            if oi_value is not None and previous_oi is not None
            else None
        )
        depth_row = depth.get(ts)
        liquidation_row = liquidation.get(ts)
        row = {
            "ts": ts,
            **cvd[ts],
            "open_interest": oi_value,
            "open_interest_change": oi_change,
            "long_liquidation_10m_usdt": None,
            "short_liquidation_10m_usdt": None,
            "liquidation_events_10m": None,
            "bid_depth_notional": None,
            "ask_depth_notional": None,
            "depth_imbalance": None,
            "depth_samples": None,
            "coverage": {
                "cvd": True,
                "open_interest": oi_value is not None,
                "liquidation": liquidation_row is not None,
                "orderbook_depth": depth_row is not None,
            },
        }
        if liquidation_row:
            row.update(liquidation_row)
        if depth_row:
            row.update(depth_row)
        result.append(row)
    return result


def main() -> int:
    args = parse_args()
    if args.days <= 0 or args.jobs <= 0:
        raise SystemExit("--days and --jobs must be positive")
    end = datetime.strptime(args.end, "%Y-%m-%d").date() if args.end else datetime.now(timezone.utc).date() - timedelta(days=1)
    start = datetime.strptime(args.start, "%Y-%m-%d").date() if args.start else end - timedelta(days=args.days - 1)
    symbol = args.symbol.upper()
    cvd: dict[int, dict] = {}
    oi: dict[int, float] = {}
    depth: dict[int, dict] = {}
    jobs = [
        (symbol, day, args.archive_dir, args.refresh, args.insecure_tls)
        for day in date_range(start, end)
    ]
    with ThreadPoolExecutor(max_workers=args.jobs) as pool:
        futures = [pool.submit(fetch_day, job) for job in jobs]
        for future in as_completed(futures):
            day, day_cvd, day_oi, day_depth = future.result()
            cvd.update(day_cvd)
            oi.update(day_oi)
            depth.update(day_depth)
            print(
                f"[microstructure] {day} cvd={len(day_cvd)} oi={len(day_oi)} depth={len(day_depth)}",
                flush=True,
            )
    liquidation = load_liquidation_tape(args.liquidation_tape)
    records = merge_records(cvd, oi, depth, liquidation)
    if not records:
        raise SystemExit("no futures 1m records were loaded")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("w", encoding="utf-8") as output:
        for record in records:
            output.write(json.dumps(record, separators=(",", ":")) + "\n")
    coverage = {
        key: sum(record["coverage"][key] for record in records)
        for key in ("cvd", "open_interest", "liquidation", "orderbook_depth")
    }
    metadata = {
        "symbol": symbol,
        "start": start.isoformat(),
        "end": end.isoformat(),
        "minutes": len(records),
        "coverage_minutes": coverage,
        "sources": {
            "cvd": "Binance USD-M futures 1m kline taker-buy volume",
            "open_interest": "Binance USD-M futures daily metrics",
            "orderbook_depth": "Binance USD-M futures daily bookDepth when available",
            "liquidation": str(args.liquidation_tape),
        },
    }
    args.output.with_suffix(args.output.suffix + ".meta.json").write_text(
        json.dumps(metadata, indent=2), encoding="utf-8"
    )
    print(f"[microstructure] wrote {args.output} minutes={len(records)} coverage={coverage}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
