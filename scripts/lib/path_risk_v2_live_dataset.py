#!/usr/bin/env python3
"""Build a research-only, window-grain Path Risk V2 dataset from live tapes."""

import argparse
import csv
import datetime as dt
import hashlib
import json
import os
import pathlib
import tempfile


FEATURE_SCHEMA = "path_risk_v2_feature_tape.v1"
SETTLEMENT_SCHEMA = "path_risk_v2_settlement_tape.v1"
DATASET_SCHEMA = "path_risk_v2_live_window_dataset.v1"
PHASES = ("m2", "m3")
PHASE_OFFSETS = {"m2": 120_000, "m3": 180_000}


def _sha256(path):
    digest = hashlib.sha256()
    with pathlib.Path(path).open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _load_features(path):
    records = {}
    with pathlib.Path(path).open(newline="") as handle:
        for row in csv.DictReader(handle):
            record_id = row["record_id"]
            if record_id in records:
                raise ValueError(f"duplicate feature record_id: {record_id}")
            records[record_id] = row
    return records


def _load_settlements(path):
    records = {}
    with pathlib.Path(path).open(newline="") as handle:
        for row in csv.DictReader(handle):
            record_id = row["record_id"]
            if record_id in records:
                raise ValueError(f"duplicate settlement record_id: {record_id}")
            records[record_id] = row
    return records


def _accepted_feature(row):
    return (
        row["schema_version"] == FEATURE_SCHEMA
        and row["quality_status"] == "accepted"
        and row["actionable"] == "false"
        and bool(row["features_json"])
    )


def _accepted_settlement(row):
    return (
        row["schema_version"] == SETTLEMENT_SCHEMA
        and row["quality_status"] == "accepted"
        and row["settlement_timely"] == "true"
        and row["actionable"] == "false"
    )


def _phase_payload(feature_row, settlement_row, start, phase):
    expected_id = f"path-v2:{start}:{phase}"
    target = start + 600_000
    scheduled = start + PHASE_OFFSETS[phase]
    feature = json.loads(feature_row["features_json"])
    observation = int(feature["observation_time_ms"])
    if (
        feature_row["record_id"] != expected_id
        or settlement_row["record_id"] != expected_id
        or feature_row["phase"] != phase
        or settlement_row["phase"] != phase
        or int(feature_row["window_start_ms"]) != start
        or int(settlement_row["window_start_ms"]) != start
        or int(feature_row["scheduled_observation_ms"]) != scheduled
        or int(feature_row["target_settlement_ms"]) != target
        or int(settlement_row["target_settlement_ms"]) != target
    ):
        raise ValueError(f"window identity mismatch: {expected_id}")
    if int(settlement_row["observation_time_ms"]) != observation:
        raise ValueError(f"observation identity mismatch: {expected_id}")
    if not (start < observation <= scheduled):
        raise ValueError(f"non-causal observation time: {expected_id}")
    return {
        "observation_time_ms": observation,
        "scheduled_observation_ms": scheduled,
        "remaining_volatility_bps": float(feature_row["m0_remaining_volatility_bps"]),
        "features": feature,
        "labels": {
            "settlement_time_ms": int(settlement_row["settlement_time_ms"]),
            "settlement_lag_ms": int(settlement_row["settlement_lag_ms"]),
            "settlement_price": float(settlement_row["settlement_price"]),
            "max_up_bps": float(settlement_row["max_up_bps"]),
            "max_down_bps": float(settlement_row["max_down_bps"]),
            "max_up_offset_ms": int(settlement_row["max_up_offset_ms"]),
            "max_down_offset_ms": int(settlement_row["max_down_offset_ms"]),
            "future_path_variation": json.loads(settlement_row["future_path_variation_json"]),
        },
    }


def build_dataset(feature_path, settlement_path, oos_start_ms=0):
    features = _load_features(feature_path)
    settlements = _load_settlements(settlement_path)
    starts = sorted(
        {
            int(row["window_start_ms"])
            for row in features.values()
            if int(row["window_start_ms"]) >= oos_start_ms
        }
    )
    rows = []
    exclusions = {"missing_phase": 0, "feature_quality": 0, "settlement_quality": 0}
    for start in starts:
        phase_rows = {}
        excluded = None
        for phase in PHASES:
            record_id = f"path-v2:{start}:{phase}"
            feature_row = features.get(record_id)
            settlement_row = settlements.get(record_id)
            if feature_row is None or settlement_row is None:
                excluded = "missing_phase"
                break
            if not _accepted_feature(feature_row):
                excluded = "feature_quality"
                break
            if not _accepted_settlement(settlement_row):
                excluded = "settlement_quality"
                break
            phase_rows[phase] = _phase_payload(feature_row, settlement_row, start, phase)
        if excluded:
            exclusions[excluded] += 1
            continue
        rows.append(
            {
                "window_start_ms": start,
                "target_settlement_ms": start + 600_000,
                "split": None,
                "phases": phase_rows,
                "actionable": False,
            }
        )

    train_end = round(len(rows) * 0.60)
    calibration_end = round(len(rows) * 0.80)
    for index, row in enumerate(rows):
        row["split"] = (
            "train" if index < train_end else "calibration" if index < calibration_end else "test"
        )
    split_windows = {
        name: sum(row["split"] == name for row in rows)
        for name in ("train", "calibration", "test")
    }
    manifest = {
        "schema_version": DATASET_SCHEMA,
        "grain": "one independent ten-minute window with paired M2/M3 phases",
        "independent_windows": len(rows),
        "phase_rows": len(rows) * 2,
        "oos_start_ms": oos_start_ms,
        "first_window_start_ms": rows[0]["window_start_ms"] if rows else None,
        "last_window_start_ms": rows[-1]["window_start_ms"] if rows else None,
        "split_policy": "chronological_60_20_20",
        "split_windows": split_windows,
        "excluded_windows": exclusions,
        "includes_t0_direction_label": False,
        "label_scope": "phase-observation-to-window-settlement path only",
        "actionable": False,
    }
    return rows, manifest


def write_dataset(rows, manifest, feature_path, settlement_path, output_dir):
    output_dir = pathlib.Path(output_dir)
    output_dir.mkdir(parents=True, exist_ok=True)
    dataset_path = output_dir / "path_risk_v2_live_windows_v1.jsonl"
    with tempfile.NamedTemporaryFile("w", dir=output_dir, delete=False) as handle:
        temporary_path = pathlib.Path(handle.name)
        for row in rows:
            handle.write(json.dumps(row, separators=(",", ":"), sort_keys=True) + "\n")
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temporary_path, dataset_path)
    manifest.update(
        {
            "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
            "sources": {
                "feature_tape": {"path": str(pathlib.Path(feature_path).resolve()), "sha256": _sha256(feature_path)},
                "settlement_tape": {"path": str(pathlib.Path(settlement_path).resolve()), "sha256": _sha256(settlement_path)},
            },
            "artifacts": {dataset_path.name: {"sha256": _sha256(dataset_path)}},
        }
    )
    manifest_path = output_dir / "source_manifest_v1.json"
    with tempfile.NamedTemporaryFile("w", dir=output_dir, delete=False) as handle:
        temporary_path = pathlib.Path(handle.name)
        json.dump(manifest, handle, indent=2, sort_keys=True)
        handle.write("\n")
        handle.flush()
        os.fsync(handle.fileno())
    os.replace(temporary_path, manifest_path)
    return dataset_path, manifest_path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--feature-tape", type=pathlib.Path, required=True)
    parser.add_argument("--settlement-tape", type=pathlib.Path, required=True)
    parser.add_argument("--oos-start-ms", type=int, default=0)
    parser.add_argument("--output-dir", type=pathlib.Path, required=True)
    args = parser.parse_args()
    rows, manifest = build_dataset(args.feature_tape, args.settlement_tape, args.oos_start_ms)
    dataset_path, manifest_path = write_dataset(
        rows, manifest, args.feature_tape, args.settlement_tape, args.output_dir
    )
    print(f"independent_windows={len(rows)}")
    print(f"dataset={dataset_path}")
    print(f"manifest={manifest_path}")


if __name__ == "__main__":
    main()
