#!/usr/bin/env python3
"""Build an immutable Path Risk dataset from local verified Binance archives."""

from __future__ import annotations

import argparse
import hashlib
import itertools
import json
import pathlib
import sys


ROOT = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "lib"))

import binance_vision_replay as replay  # noqa: E402


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Build a non-actionable Path Risk replay from an audited M2/M3 replay."
    )
    parser.add_argument("--replay-dir", required=True, type=pathlib.Path)
    parser.add_argument("--output-dir", required=True, type=pathlib.Path)
    parser.add_argument(
        "--v2-only",
        action="store_true",
        help="write only the compact V2 training dataset, leaving V1 artifacts untouched",
    )
    return parser.parse_args()


def file_sha256(path: pathlib.Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def main() -> int:
    args = parse_args()
    if args.output_dir.exists():
        raise SystemExit(f"artifact output already exists: {args.output_dir}")
    source_manifest_path = args.replay_dir / "manifest.json"
    source_dataset_path = args.replay_dir / "reconstructed_dataset.json"
    if not source_manifest_path.is_file() or not source_dataset_path.is_file():
        raise SystemExit(f"audited replay is incomplete: {args.replay_dir}")
    source_manifest = json.loads(source_manifest_path.read_text(encoding="utf-8"))
    source_dataset = json.loads(source_dataset_path.read_text(encoding="utf-8"))
    if source_manifest.get("protocol_version") != replay.PROTOCOL_VERSION:
        raise SystemExit("unsupported source replay protocol")
    if source_dataset.get("source_quality") != "reconstructed":
        raise SystemExit("path replay requires source_quality=reconstructed")
    expected_dataset_sha = source_manifest["artifact_sha256"]["reconstructed_dataset.json"]
    actual_dataset_sha = file_sha256(source_dataset_path)
    if expected_dataset_sha != actual_dataset_sha:
        raise SystemExit("source reconstructed dataset checksum mismatch")

    agg_archives = sorted(
        (item for item in source_manifest["archives"] if item["kind"] == "aggTrades"),
        key=lambda item: item["date"],
    )
    for item in agg_archives:
        path = pathlib.Path(item["path"])
        if not path.is_file():
            raise SystemExit(f"source aggregate trade archive is missing: {path}")
        actual = file_sha256(path)
        if actual != item["sha256"]:
            raise SystemExit(f"source aggregate trade checksum mismatch: {path}")

    def archive_trades():
        for index, item in enumerate(agg_archives, start=1):
            path = pathlib.Path(item["path"])
            print(f"[路径源] {index}/{len(agg_archives)} · {item['date']}", flush=True)
            yield replay.iter_agg_trade_zip_path(path)

    path_events = replay.build_reconstructed_path_events_streaming(
        source_dataset["events"],
        itertools.chain.from_iterable(archive_trades()),
        include_v2_features=True,
    )
    manifest_fields = {
        "symbol": source_manifest["symbol"],
        "range_start": source_manifest["range_start"],
        "range_end": source_manifest["range_end"],
        "source_replay_dir": str(args.replay_dir),
        "source_replay_manifest_sha256": file_sha256(source_manifest_path),
        "source_reconstructed_dataset_sha256": actual_dataset_sha,
        "archives": agg_archives,
    }
    payloads = replay.build_path_v2_artifact_payloads(path_events, manifest_fields)
    if not args.v2_only:
        payloads.update(replay.build_path_artifact_payloads(path_events, manifest_fields))
    replay.write_artifact_directory(args.output_dir, payloads)
    compressed_v2 = replay.compress_path_v2_dataset(args.output_dir)
    print(f"[完成] 路径事件={len(path_events)} · 阶段={len(path_events) * 2}")
    if not args.v2_only:
        compressed_v1 = replay.compress_path_dataset(args.output_dir)
        print(f"[压缩 V1] {compressed_v1}")
    print(f"[压缩 V2] {compressed_v2}")
    print(f"[输出] {args.output_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
