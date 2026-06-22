#!/usr/bin/env python3
"""Backfill Binance public kline zip archives into the local JSON backtest cache.

This intentionally uses Binance Data Vision archives instead of REST pagination.
REST remains useful for small live gaps; large historical runs should be seeded
from monthly/daily public zip files.
"""

from __future__ import annotations

import argparse
import csv
import io
import json
import math
import ssl
import sys
import time
import urllib.error
import urllib.request
import zipfile
from dataclasses import dataclass
from datetime import date, datetime, timedelta, timezone
from pathlib import Path


BASE_URL = "https://data.binance.vision/data"
DEFAULT_CACHE_DIR = Path(".cache/backtest")
DEFAULT_ARCHIVE_DIR = Path(".cache/binance_public")


@dataclass(frozen=True)
class SeriesSpec:
    name: str
    market_path: str
    symbol: str
    interval: str
    output_name: str
    limit: int


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Backfill local backtest candle cache from Binance public kline archives."
    )
    parser.add_argument("--symbol", default="BTCUSDT")
    parser.add_argument("--limit-1m", type=int, default=500_000)
    parser.add_argument(
        "--limit-5m",
        type=int,
        default=100_200,
        help="5m bars needed for a 500k 1m run are about 100k; raise if you want more.",
    )
    parser.add_argument("--cache-dir", type=Path, default=DEFAULT_CACHE_DIR)
    parser.add_argument("--archive-dir", type=Path, default=DEFAULT_ARCHIVE_DIR)
    parser.add_argument(
        "--end-date",
        default=None,
        help="UTC archive end date, YYYY-MM-DD. Defaults to yesterday UTC because current daily archives are incomplete.",
    )
    parser.add_argument(
        "--refresh-archives",
        action="store_true",
        help="Re-download existing zip archives.",
    )
    parser.add_argument(
        "--insecure-tls",
        action="store_true",
        help="Disable TLS certificate verification for Python installations with a broken local CA store.",
    )
    return parser.parse_args()


def month_start(day: date) -> date:
    return date(day.year, day.month, 1)


def add_month(day: date) -> date:
    if day.month == 12:
        return date(day.year + 1, 1, 1)
    return date(day.year, day.month + 1, 1)


def month_range(start: date, end: date) -> list[date]:
    months = []
    current = month_start(start)
    last = month_start(end)
    while current <= last:
        months.append(current)
        current = add_month(current)
    return months


def day_range(start: date, end: date) -> list[date]:
    if start > end:
        return []
    days = []
    current = start
    while current <= end:
        days.append(current)
        current += timedelta(days=1)
    return days


def interval_minutes(interval: str) -> int:
    if not interval.endswith("m"):
        raise ValueError(f"unsupported interval for backfill: {interval}")
    return int(interval[:-1])


def normalize_ts_ms(value: str) -> int:
    ts = int(value)
    # Binance spot public data is microsecond-based from 2025-01-01 onward.
    if ts > 10_000_000_000_000:
        ts //= 1_000
    return ts


def candle_from_row(row: list[str]) -> dict:
    return {
        "open_time": normalize_ts_ms(row[0]),
        "close_time": normalize_ts_ms(row[6]),
        "open": float(row[1]),
        "high": float(row[2]),
        "low": float(row[3]),
        "close": float(row[4]),
        "volume": float(row[5]),
        "is_closed": True,
    }


def archive_url(spec: SeriesSpec, cadence: str, archive_date: date) -> str:
    if cadence == "monthly":
        stamp = archive_date.strftime("%Y-%m")
    elif cadence == "daily":
        stamp = archive_date.strftime("%Y-%m-%d")
    else:
        raise ValueError(cadence)
    filename = f"{spec.symbol}-{spec.interval}-{stamp}.zip"
    return (
        f"{BASE_URL}/{spec.market_path}/{cadence}/klines/"
        f"{spec.symbol}/{spec.interval}/{filename}"
    )


def cached_archive_path(archive_dir: Path, spec: SeriesSpec, cadence: str, archive_date: date) -> Path:
    if cadence == "monthly":
        stamp = archive_date.strftime("%Y-%m")
    else:
        stamp = archive_date.strftime("%Y-%m-%d")
    return archive_dir / spec.market_path / cadence / spec.symbol / spec.interval / (
        f"{spec.symbol}-{spec.interval}-{stamp}.zip"
    )


def download_archive(
    url: str,
    path: Path,
    refresh: bool,
    insecure_tls: bool,
) -> bytes | None:
    if path.exists() and not refresh:
        return path.read_bytes()
    path.parent.mkdir(parents=True, exist_ok=True)
    context = ssl._create_unverified_context() if insecure_tls else None
    last_error: Exception | None = None
    for attempt in range(1, 6):
        try:
            with urllib.request.urlopen(url, timeout=45, context=context) as response:
                data = response.read()
            path.write_bytes(data)
            return data
        except urllib.error.HTTPError as err:
            if err.code == 404:
                return None
            last_error = err
        except urllib.error.URLError as err:
            if not insecure_tls and isinstance(err.reason, ssl.SSLCertVerificationError):
                print(
                    "[warn] local Python CA store rejected Binance certificate; "
                    "retrying this archive with --insecure-tls behavior",
                    file=sys.stderr,
                )
                return download_archive(url, path, refresh, True)
            last_error = err
        if attempt < 5:
            delay = min(2 ** (attempt - 1), 8)
            print(
                f"[warn] download failed attempt={attempt}/5; retrying in {delay}s: {url}",
                file=sys.stderr,
                flush=True,
            )
            time.sleep(delay)
    assert last_error is not None
    raise RuntimeError(f"download failed: {url}: {last_error}") from last_error


def parse_zip_csv(data: bytes) -> list[dict]:
    with zipfile.ZipFile(io.BytesIO(data)) as zf:
        csv_names = [name for name in zf.namelist() if name.endswith(".csv")]
        if not csv_names:
            return []
        with zf.open(csv_names[0]) as raw:
            text = io.TextIOWrapper(raw, encoding="utf-8", newline="")
            rows = []
            for row in csv.reader(text):
                if len(row) < 7 or row[0] == "open_time":
                    continue
                rows.append(candle_from_row(row))
            return rows


def load_series(
    spec: SeriesSpec,
    archive_dir: Path,
    end_date: date,
    refresh: bool,
    insecure_tls: bool,
) -> list[dict]:
    minutes = interval_minutes(spec.interval)
    lookback_days = math.ceil(spec.limit * minutes / 1440) + 45
    start_date = end_date - timedelta(days=lookback_days)
    current_month = month_start(end_date)
    monthly_end = current_month - timedelta(days=1)
    candles_by_open: dict[int, dict] = {}

    for month in month_range(start_date, monthly_end):
        url = archive_url(spec, "monthly", month)
        path = cached_archive_path(archive_dir, spec, "monthly", month)
        print(f"[public-data] {spec.name} monthly {month:%Y-%m}", flush=True)
        data = download_archive(url, path, refresh, insecure_tls)
        if data is None:
            month_end = add_month(month) - timedelta(days=1)
            for day in day_range(month, min(month_end, end_date)):
                fetch_daily(spec, archive_dir, day, refresh, insecure_tls, candles_by_open)
            continue
        for candle in parse_zip_csv(data):
            candles_by_open[candle["open_time"]] = candle

    for day in day_range(current_month, end_date):
        fetch_daily(spec, archive_dir, day, refresh, insecure_tls, candles_by_open)

    candles = sorted(candles_by_open.values(), key=lambda candle: candle["open_time"])
    if len(candles) > spec.limit:
        candles = candles[-spec.limit :]
    return candles


def fetch_daily(
    spec: SeriesSpec,
    archive_dir: Path,
    day: date,
    refresh: bool,
    insecure_tls: bool,
    candles_by_open: dict[int, dict],
) -> None:
    url = archive_url(spec, "daily", day)
    path = cached_archive_path(archive_dir, spec, "daily", day)
    print(f"[public-data] {spec.name} daily {day:%Y-%m-%d}", flush=True)
    data = download_archive(url, path, refresh, insecure_tls)
    if data is None:
        return
    for candle in parse_zip_csv(data):
        candles_by_open[candle["open_time"]] = candle


def write_cache(cache_dir: Path, spec: SeriesSpec, candles: list[dict]) -> None:
    cache_dir.mkdir(parents=True, exist_ok=True)
    output = cache_dir / spec.output_name
    output.write_text(json.dumps(candles, separators=(",", ":")), encoding="utf-8")
    first = datetime.fromtimestamp(candles[0]["open_time"] / 1000, tz=timezone.utc)
    last = datetime.fromtimestamp(candles[-1]["open_time"] / 1000, tz=timezone.utc)
    print(
        f"[cache] wrote {output} candles={len(candles)} "
        f"range={first:%Y-%m-%d %H:%M}..{last:%Y-%m-%d %H:%M} UTC",
        flush=True,
    )


def main() -> int:
    args = parse_args()
    end_date = (
        datetime.strptime(args.end_date, "%Y-%m-%d").date()
        if args.end_date
        else datetime.now(timezone.utc).date() - timedelta(days=1)
    )
    symbol = args.symbol.upper()
    specs = [
        SeriesSpec(
            name="futures 1m",
            market_path="futures/um",
            symbol=symbol,
            interval="1m",
            output_name=f"futures_{symbol}_PERPETUAL_1m.json",
            limit=args.limit_1m,
        ),
        SeriesSpec(
            name="futures 5m",
            market_path="futures/um",
            symbol=symbol,
            interval="5m",
            output_name=f"futures_{symbol}_PERPETUAL_5m.json",
            limit=args.limit_5m,
        ),
        SeriesSpec(
            name="spot 1m",
            market_path="spot",
            symbol=symbol,
            interval="1m",
            output_name=f"spot_{symbol}_none_1m.json",
            limit=args.limit_1m,
        ),
    ]
    for spec in specs:
        candles = load_series(
            spec,
            args.archive_dir,
            end_date,
            args.refresh_archives,
            args.insecure_tls,
        )
        if len(candles) < spec.limit:
            print(
                f"[warn] {spec.name} only loaded {len(candles)}/{spec.limit} candles",
                file=sys.stderr,
            )
        write_cache(args.cache_dir, spec, candles)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
