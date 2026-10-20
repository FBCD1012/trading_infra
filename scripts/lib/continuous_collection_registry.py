#!/usr/bin/env python3
"""Publish a bounded, display-only registry of continuous collection reports."""

import argparse
import json
import os
from pathlib import Path
import tempfile


SCHEMA = "continuous_collection_registry.v1"
REPORT_SCHEMA = "continuous_depth_collection.v2"
PROGRESS_SCHEMA = "training_sample_progress.v1"
MAX_REPORT_BYTES = 2 * 1024 * 1024
MAX_GENERATIONS = 64


def valid_report(path: Path) -> bool:
    try:
        if not path.is_file() or path.stat().st_size > MAX_REPORT_BYTES:
            return False
        value = json.loads(path.read_bytes())
        return (
            value.get("schema_version") == REPORT_SCHEMA
            and value.get("progress_protocol") == PROGRESS_SCHEMA
            and value.get("actionable") is False
            and isinstance(value.get("training_progress"), dict)
        )
    except (OSError, ValueError, TypeError):
        return False


def durable_replace(path: Path, payload: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    data = (json.dumps(payload, ensure_ascii=False, indent=2, sort_keys=True) + "\n").encode()
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(
            dir=path.parent,
            prefix=f".{path.name}.",
            suffix=".tmp",
            delete=False,
        ) as handle:
            temporary = Path(handle.name)
            handle.write(data)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, path)
        temporary = None
        directory_fd = os.open(path.parent, os.O_RDONLY)
        try:
            os.fsync(directory_fd)
        finally:
            os.close(directory_fd)
    finally:
        if temporary is not None:
            try:
                temporary.unlink()
            except FileNotFoundError:
                pass


def write_registry(args: argparse.Namespace) -> None:
    registry = args.registry.resolve()
    current = args.current_report.resolve()
    generation_root = args.generation_root.resolve()
    try:
        current.relative_to(generation_root)
    except ValueError as error:
        raise SystemExit("current report is outside the generation root") from error
    if not valid_report(current):
        raise SystemExit(f"current collection report is not ready: {current}")

    candidates = []
    if args.legacy_report is not None:
        candidates.append(args.legacy_report.resolve())
    if generation_root.is_dir():
        candidates.extend(
            child.resolve() / "continuous_depth" / "report.json"
            for child in generation_root.iterdir()
            if child.is_dir()
        )
    candidates.append(current)

    reports = sorted({path for path in candidates if valid_report(path)})
    if current not in reports:
        raise SystemExit("current collection report was not admitted to the registry")
    if len(reports) > MAX_GENERATIONS:
        raise SystemExit(f"too many collection generations: {len(reports)} > {MAX_GENERATIONS}")
    durable_replace(
        registry,
        {
            "schema_version": SCHEMA,
            "actionable": False,
            "current_report": str(current),
            "reports": [str(path) for path in reports],
        },
    )
    print(f"[代际] 当前 {current.parent.parent.name}｜累计报告 {len(reports)}")


def parser() -> argparse.ArgumentParser:
    result = argparse.ArgumentParser()
    subcommands = result.add_subparsers(dest="command", required=True)
    write = subcommands.add_parser("write")
    write.add_argument("--registry", type=Path, required=True)
    write.add_argument("--current-report", type=Path, required=True)
    write.add_argument("--generation-root", type=Path, required=True)
    write.add_argument("--legacy-report", type=Path)
    return result


def main() -> None:
    args = parser().parse_args()
    if args.command == "write":
        write_registry(args)


if __name__ == "__main__":
    main()
