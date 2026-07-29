#!/usr/bin/env python3
"""Archive one formal research generation without truncating its files."""

from __future__ import annotations

import argparse
from contextlib import contextmanager
import hashlib
import json
import os
import re
import signal
import subprocess
import sys
import tarfile
from datetime import datetime, timezone
from pathlib import Path
from typing import Callable, Dict, Iterable, List, Optional, Set, Tuple


DEFAULT_PATHS = {
    "governance.state_path": "artifacts/governance/alpha_governance_state.json",
    "research_outputs.alpha_context_edge_report_template": "artifacts/research_runs/alpha_strategy_test_{timestamp}.json",
    "research_outputs.microstructure_edge_report_template": "artifacts/research_runs/microstructure_edge_{timestamp}.json",
    "research_outputs.microstructure_asof_reversal_report_template": "artifacts/research_runs/microstructure_asof_reversal_{timestamp}.json",
    "research_outputs.three_state_backtest_report_template": "artifacts/research_runs/three_state_backtest_{timestamp}.json.gz",
    "research_outputs.ten_minute_pricing_report_template": "artifacts/research_runs/ten_minute_pricing_{timestamp}.json.gz",
    "research_outputs.poly_two_leg_report_template": "artifacts/research_runs/poly_two_leg_report_{timestamp}.json.gz",
    "research_outputs.forward_edge_report_template": "artifacts/research_runs/microstructure_edge_forward_{window_start}_{window_end}.json",
    "research_outputs.forward_asof_reversal_report_template": "artifacts/research_runs/microstructure_asof_reversal_{window_start}_{window_end}.json",
    "research_outputs.forward_edge_state_path": "artifacts/research_runs/microstructure_edge_forward.state",
    "polymarket.research_context_csv_path": "logs/polymarket_research_context_v2.csv",
    "cross_market_probability.signals_csv_path": "logs/cross_market_probability_signals_v1.csv",
    "cross_market_probability.pending_path": "logs/cross_market_probability_pending_v1.json",
    "settlement.database_path": "logs/settlement_control_v1.sqlite3",
    "ten_minute_pricing.samples_path": "logs/ten_minute_pricing_samples_v4.csv",
    "ten_minute_pricing.markouts_path": "logs/ten_minute_pricing_markouts_v4.csv",
    "ten_minute_pricing.pending_path": "logs/ten_minute_pricing_pending_v4.json",
    "poly_two_leg_research.samples_path": "logs/poly_two_leg_samples_v3.csv",
    "poly_two_leg_research.markouts_path": "logs/poly_two_leg_markouts_v3.csv",
    "poly_two_leg_research.pending_path": "logs/poly_two_leg_pending_v3.json",
    "poly_two_leg_research.markov_model_path": "logs/poly_markov_model_v3.json",
    "poly_two_leg_research.fusion_model_path": "logs/cross_market_fusion_model_v3.json",
    "poly_two_leg_research.governance.state_path": "logs/cross_market_fusion_state_v3.json",
    "ten_minute_candidate_mining.state_path": "logs/ten_minute_candidate_validation_v6.json",
    "ten_minute_candidate_mining.report_template": "artifacts/research_runs/ten_minute_candidates/ten_minute_candidates_v6_{timestamp}.json",
    "ten_minute_candidate_mining.fair_model_path": "logs/ten_minute_fair_model_v3.json",
    "microstructure_freeze.state_path": "logs/frozen_microstructure_validation_v3.json",
    "microstructure_freeze.report_template": "artifacts/research_runs/frozen_validation/frozen_validation_v3_{timestamp}.json",
    "alert.alpha_paper_settlement_csv_path": "logs/alpha_paper_settlements_microstructure_v3.csv",
    "alert.alpha_context_markouts_csv_path": "logs/alpha_context_markouts_v3.csv",
    "alert.alpha_event_liquidity_tape_csv_path": "logs/alpha_event_liquidity_tape_microstructure_v2.csv",
    "alert.alpha_event_liquidity_summary_csv_path": "logs/alpha_event_liquidity_summary_microstructure_v2.csv",
    "alert.microstructure_time_windows_csv_path": "logs/microstructure_time_windows_v2.csv",
    "alert.shadow_queue_orders_csv_path": "logs/shadow_queue_orders_v3.csv",
    "alert.microstructure_state_samples_csv_path": "logs/microstructure_state_samples_v3.csv",
    "alert.depth_behavior_windows_csv_path": "logs/depth_behavior_windows_v3.csv",
    "alert.microstructure_markouts_csv_path": "logs/microstructure_markouts_v3.csv",
}

TEMPLATE_KEYS = {
    key for key in DEFAULT_PATHS if key.endswith("_template") or key.endswith("report_template")
}
CSV_KEYS = {key for key, value in DEFAULT_PATHS.items() if value.endswith(".csv")}
DERIVED_PENDING_KEYS = {
    "alert.alpha_paper_settlement_csv_path",
    "alert.alpha_context_markouts_csv_path",
    "alert.microstructure_markouts_csv_path",
}
TEMPLATE_FIELD = re.compile(r"\{[^{}]+\}")
GENERATION_ID = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$")
WRITER_COMMAND = re.compile(
    r"(?:"
    r"(?:^|[/\s])(?:trading_system|trading-system)(?:\s|$)"
    r"|scripts/(?:start_services|start_research_supervised|start_all_strategy_research|"
    r"test_alpha_strategies|watch_microstructure_edge|watch_alpha_context_edge)\.sh"
    r")"
)


def read_yaml_scalars(config_path: Path) -> Dict[str, str]:
    values: Dict[str, str] = {}
    stack = []
    for raw_line in config_path.read_text(encoding="utf-8").splitlines():
        content = raw_line.split("#", 1)[0].rstrip()
        if not content.strip() or ":" not in content:
            continue
        indent = len(content) - len(content.lstrip(" "))
        stripped = content.strip()
        key, separator, raw_value = stripped.partition(":")
        if not separator or not key:
            continue
        while stack and indent <= stack[-1][0]:
            stack.pop()
        dotted_key = ".".join([item[1] for item in stack] + [key])
        value = raw_value.strip()
        if value:
            if dotted_key in DEFAULT_PATHS and (
                value.startswith(("[", "{")) or value in {"|", ">", "|-", ">-"}
            ):
                raise ValueError(f"research path must be a scalar path: {dotted_key}")
            if value.startswith(("[", "{")):
                continue
            values[dotted_key] = value.strip("'\"")
        else:
            if dotted_key in DEFAULT_PATHS:
                raise ValueError(f"research path must be a scalar path: {dotted_key}")
            stack.append((indent, key))
    return values


def _safe_candidate(root: Path, archive_root: Path, value: str) -> Path:
    candidate = Path(value)
    if not candidate.is_absolute():
        candidate = root / candidate
    root_resolved = root.resolve()
    lexical = Path(os.path.abspath(candidate))
    try:
        lexical_relative = lexical.relative_to(root_resolved)
    except ValueError as error:
        raise ValueError(f"research path escapes repository: {value}") from error
    probe = root_resolved
    for part in lexical_relative.parts:
        probe /= part
        if probe.is_symlink():
            raise ValueError(f"research path contains a symlink: {value}")
    resolved = candidate.resolve(strict=False)
    try:
        resolved.relative_to(root_resolved)
    except ValueError as error:
        raise ValueError(f"research path escapes repository: {value}") from error
    archive_resolved = archive_root.resolve(strict=False)
    try:
        resolved.relative_to(archive_resolved)
    except ValueError:
        pass
    else:
        raise ValueError(f"research path overlaps archive destination: {value}")
    if resolved.exists() and not resolved.is_file():
        raise ValueError(f"research path must be a regular file: {value}")
    return resolved


def _existing(candidates: Iterable[Path]) -> Set[Path]:
    return {path for path in candidates if path.exists()}


def _managed_rotations(path: Path) -> Set[Path]:
    if not path.parent.exists():
        return set()
    pattern = re.compile(rf"^{re.escape(path.name)}\.\d+(?:\.gz)?$")
    return {
        candidate
        for candidate in path.parent.iterdir()
        if candidate.is_file() and not candidate.is_symlink() and pattern.fullmatch(candidate.name)
    }


def _template_matches(path: Path) -> Set[Path]:
    pattern = TEMPLATE_FIELD.sub("*", path.name)
    if pattern == path.name:
        return _existing([path])
    if not path.parent.exists():
        return set()
    return {
        candidate
        for candidate in path.parent.glob(pattern)
        if candidate.is_file() and not candidate.is_symlink()
    }


def build_inventory(root: Path, config_path: Path, archive_root: Path) -> List[Path]:
    root = root.resolve()
    archive_root = archive_root if archive_root.is_absolute() else root / archive_root
    configured = DEFAULT_PATHS.copy()
    configured.update(
        {
            key: value
            for key, value in read_yaml_scalars(config_path).items()
            if key in DEFAULT_PATHS
        }
    )

    inventory: Set[Path] = set()
    resolved_paths = {
        key: _safe_candidate(root, archive_root, value)
        for key, value in configured.items()
    }
    for key, path in resolved_paths.items():
        if key in TEMPLATE_KEYS:
            inventory.update(_template_matches(path))
        elif path.exists():
            inventory.add(path)
        if key in CSV_KEYS:
            inventory.update(_managed_rotations(path))

    database = resolved_paths["settlement.database_path"]
    inventory.update(_existing([Path(f"{database}-wal"), Path(f"{database}-shm")]))
    for key in DERIVED_PENDING_KEYS:
        pending = _safe_candidate(root, archive_root, f"{resolved_paths[key]}.pending.json")
        if pending.exists():
            inventory.add(pending)

    return sorted(inventory, key=lambda path: path.relative_to(root).as_posix())


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as source:
        while chunk := source.read(1024 * 1024):
            digest.update(chunk)
    return digest.hexdigest()


def _utc_now() -> str:
    return datetime.now(timezone.utc).isoformat(timespec="seconds").replace("+00:00", "Z")


def _default_run_id() -> str:
    return datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")


def _validated_generation_id(run_id: Optional[str]) -> str:
    generation_id = run_id or _default_run_id()
    if not GENERATION_ID.fullmatch(generation_id) or generation_id in {".", ".."}:
        raise ValueError(
            "generation id must use only letters, digits, dot, underscore, or hyphen"
        )
    return generation_id


def _validated_archive_root(root: Path, archive_root: Path) -> Path:
    candidate = archive_root if archive_root.is_absolute() else root / archive_root
    lexical = Path(os.path.abspath(candidate))
    try:
        relative = lexical.relative_to(root)
    except ValueError as error:
        raise ValueError(f"archive root must remain inside repository: {archive_root}") from error
    probe = root
    for part in relative.parts:
        probe /= part
        if probe.is_symlink():
            raise ValueError(f"archive root contains a symlink: {archive_root}")
    resolved = candidate.resolve(strict=False)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"archive root must remain inside repository: {archive_root}") from error
    return resolved


def _validated_config_path(root: Path, config_path: Path) -> Path:
    candidate = config_path if config_path.is_absolute() else root / config_path
    resolved = candidate.resolve(strict=True)
    try:
        resolved.relative_to(root)
    except ValueError as error:
        raise ValueError(f"config path must remain inside repository: {config_path}") from error
    if candidate.is_symlink() or not resolved.is_file():
        raise ValueError(f"config path must be a regular non-symlink file: {config_path}")
    return resolved


def _atomic_json(path: Path, payload: object) -> None:
    temporary = path.with_name(f".{path.name}.tmp-{os.getpid()}")
    with temporary.open("w", encoding="utf-8") as destination:
        json.dump(payload, destination, ensure_ascii=False, indent=2, sort_keys=True)
        destination.write("\n")
        destination.flush()
        os.fsync(destination.fileno())
    temporary.replace(path)
    directory_fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(directory_fd)
    finally:
        os.close(directory_fd)


def _atomic_text(path: Path, content: str) -> None:
    temporary = path.with_name(f".{path.name}.tmp-{os.getpid()}")
    with temporary.open("w", encoding="utf-8") as destination:
        destination.write(content)
        destination.flush()
        os.fsync(destination.fileno())
    temporary.replace(path)
    directory_fd = os.open(path.parent, os.O_RDONLY)
    try:
        os.fsync(directory_fd)
    finally:
        os.close(directory_fd)


@contextmanager
def _ignore_sigint():
    try:
        previous_handler = signal.getsignal(signal.SIGINT)
        signal.signal(signal.SIGINT, signal.SIG_IGN)
    except ValueError:
        previous_handler = None
    try:
        yield
    finally:
        if previous_handler is not None:
            signal.signal(signal.SIGINT, previous_handler)


def _snapshot(root: Path, inventory: Iterable[Path]) -> List[Dict[str, object]]:
    records = []
    for source in inventory:
        stat = source.stat()
        records.append(
            {
                "source": source.relative_to(root).as_posix(),
                "size": stat.st_size,
                "mtime_ns": stat.st_mtime_ns,
                "sha256": _sha256_file(source),
            }
        )
    return records


def plan_generation(
    root: Path,
    config_path: Path,
    archive_root: Path,
    run_id: Optional[str] = None,
) -> Dict[str, object]:
    root = root.resolve()
    config_path = _validated_config_path(root, config_path)
    archive_root = _validated_archive_root(root, archive_root)
    generation_id = _validated_generation_id(run_id)
    inventory = build_inventory(root, config_path, archive_root)
    records = _snapshot(root, inventory)
    return {
        "generation_id": generation_id,
        "archive_path": str(archive_root / generation_id),
        "inventory": [record["source"] for record in records],
        "file_count": len(records),
        "total_bytes": sum(int(record["size"]) for record in records),
        "files": records,
    }


def _print_archive_progress(
    index: int,
    count: int,
    percentage: int,
    relative: str,
    stream,
) -> None:
    display_path = relative if len(relative) <= 72 else f"…{relative[-71:]}"
    message = f"[ARCHIVE] {percentage:3d}% {index:3d}/{count} {display_path}"
    if stream.isatty():
        stream.write(f"\r\033[2K{message}")
        if index == count:
            stream.write("\n")
    else:
        stream.write(f"{message}\n")
    stream.flush()


def _create_tarball(
    run_path: Path,
    records: List[Dict[str, object]],
    archive_hook: Optional[Callable[[int, int, Dict[str, object]], None]] = None,
) -> Path:
    tar_path = run_path / "research-generation.tar.gz.partial"
    total_bytes = sum(int(record["size"]) for record in records)
    archived_bytes = 0
    archive = tarfile.open(tar_path, "w:gz", compresslevel=1)
    try:
        for index, record in enumerate(records, start=1):
            relative = str(record["source"])
            archive.add(run_path / "files" / relative, arcname=f"files/{relative}", recursive=False)
            archived_bytes += int(record["size"])
            percentage = 100 if total_bytes == 0 else int(archived_bytes * 100 / total_bytes)
            _print_archive_progress(index, len(records), percentage, relative, sys.stderr)
            if archive_hook is not None:
                archive_hook(index, len(records), record)
        archive.add(run_path / "manifest.json", arcname="manifest.json", recursive=False)
        archive.add(run_path / "archive-event.json", arcname="archive-event.json", recursive=False)
        archive.close()
    except BaseException:
        with _ignore_sigint():
            try:
                archive.close()
            except Exception:
                pass
        raise
    return tar_path


def _verify_tarball(tar_path: Path, records: List[Dict[str, object]]) -> None:
    expected = {f"files/{record['source']}" for record in records}
    expected.update({"manifest.json", "archive-event.json"})
    with tarfile.open(tar_path, "r:gz") as archive:
        members = archive.getmembers()
        names = {member.name for member in members}
        if names != expected or len(members) != len(expected):
            raise RuntimeError("archive member set does not match frozen inventory")
        for record in records:
            name = f"files/{record['source']}"
            member = archive.getmember(name)
            if not member.isfile():
                raise RuntimeError(f"archive member is not a regular file: {name}")
            extracted = archive.extractfile(member)
            if extracted is None:
                raise RuntimeError(f"archive member cannot be read: {name}")
            digest = hashlib.sha256()
            size = 0
            while chunk := extracted.read(1024 * 1024):
                digest.update(chunk)
                size += len(chunk)
            if size != record["size"] or digest.hexdigest() != record["sha256"]:
                raise RuntimeError(f"archive member integrity mismatch: {name}")


def _rollback_moves(journal: List[Tuple[Path, Path]]) -> None:
    conflicts = []
    missing = []
    for source, destination in reversed(journal):
        if source.exists():
            conflicts.append(str(source))
            continue
        if destination.exists():
            source.parent.mkdir(parents=True, exist_ok=True)
            destination.replace(source)
        else:
            missing.append(str(destination))
    if conflicts:
        raise RuntimeError(
            "rollback refused to overwrite newly-created active paths: "
            + ", ".join(conflicts)
        )
    if missing:
        raise RuntimeError("rollback sources are missing: " + ", ".join(missing))


def _process_cwd(pid: int) -> Optional[Path]:
    try:
        result = subprocess.run(
            ["lsof", "-a", "-p", str(pid), "-d", "cwd", "-Fn"],
            check=False,
            capture_output=True,
            text=True,
        )
    except OSError:
        return None
    for line in result.stdout.splitlines():
        if line.startswith("n") and len(line) > 1:
            return Path(line[1:]).resolve(strict=False)
    return None


def _belongs_to_checkout(path: Optional[Path], root: Path) -> bool:
    if path is None:
        return False
    try:
        path.relative_to(root)
        return True
    except ValueError:
        return False


def find_project_writer_processes(root: Path) -> List[Dict[str, object]]:
    root = root.resolve()
    try:
        result = subprocess.run(
            ["ps", "-axo", "pid=,command="],
            check=True,
            capture_output=True,
            text=True,
        )
    except (OSError, subprocess.CalledProcessError) as error:
        raise RuntimeError(f"cannot inspect running processes safely: {error}") from error

    detected = []
    for line in result.stdout.splitlines():
        stripped = line.strip()
        if not stripped:
            continue
        pid_text, separator, command = stripped.partition(" ")
        if not separator or not pid_text.isdigit() or not WRITER_COMMAND.search(command):
            continue
        pid = int(pid_text)
        if pid in {os.getpid(), os.getppid()}:
            continue
        cwd = _process_cwd(pid)
        command_has_root = str(root) in command
        if command_has_root or _belongs_to_checkout(cwd, root):
            detected.append(
                {
                    "pid": pid,
                    "command": command,
                    "cwd": str(cwd) if cwd is not None else None,
                }
            )
    return detected


def assert_project_idle(
    root: Path,
    detected_processes: Optional[List[Dict[str, object]]] = None,
) -> None:
    processes = (
        find_project_writer_processes(root)
        if detected_processes is None
        else detected_processes
    )
    if not processes:
        return
    details = "; ".join(
        f"pid={process.get('pid')} command={process.get('command')} cwd={process.get('cwd')}"
        for process in processes
    )
    raise RuntimeError(f"project research writers are still running: {details}")


def archive_generation(
    root: Path,
    config_path: Path,
    archive_root: Path,
    run_id: Optional[str] = None,
    failure_hook: Optional[Callable[[int, Path, Path], None]] = None,
    detected_processes: Optional[List[Dict[str, object]]] = None,
    archive_hook: Optional[Callable[[int, int, Dict[str, object]], None]] = None,
) -> Dict[str, object]:
    root = root.resolve()
    config_path = _validated_config_path(root, config_path)
    archive_root = _validated_archive_root(root, archive_root)
    assert_project_idle(root, detected_processes)
    plan = plan_generation(root, config_path, archive_root, run_id)
    generation_id = str(plan["generation_id"])
    run_path = Path(str(plan["archive_path"]))
    if run_path.exists():
        raise FileExistsError(f"archive generation already exists: {run_path}")

    records = list(plan["files"])
    journal: List[Tuple[Path, Path]] = []
    event_path = run_path / "archive-event.json"
    try:
        run_path.mkdir(parents=True, exist_ok=False)
        (run_path / "files").mkdir()
        for record in records:
            source = root / str(record["source"])
            destination = run_path / "files" / str(record["source"])
            destination.parent.mkdir(parents=True, exist_ok=True)
            source.replace(destination)
            journal.append((source, destination))
            if failure_hook is not None:
                failure_hook(len(journal), source, destination)

        manifest = {
            "schema_version": 1,
            "generation_id": generation_id,
            "created_at": _utc_now(),
            "files": records,
            "file_count": len(records),
            "total_bytes": plan["total_bytes"],
        }
        _atomic_json(run_path / "manifest.json", manifest)
        event = {
            "schema_version": 1,
            "generation_id": generation_id,
            "archived_at": _utc_now(),
            "status": "verified",
            "config_path": config_path.relative_to(root).as_posix(),
            "config_sha256": _sha256_file(config_path),
            "file_count": len(records),
            "total_bytes": plan["total_bytes"],
        }
        _atomic_json(event_path, event)
        partial_tar_path = _create_tarball(run_path, records, archive_hook)
        _verify_tarball(partial_tar_path, records)
        tar_path = run_path / "research-generation.tar.gz"
        partial_tar_path.replace(tar_path)
        tar_sha256 = _sha256_file(tar_path)
        hash_path = tar_path.with_name(f"{tar_path.name}.sha256")
        _atomic_text(hash_path, f"{tar_sha256}  {tar_path.name}\n")
        return {
            **plan,
            "status": "verified",
            "archive_path": str(run_path),
            "tarball_path": str(tar_path),
            "tarball_sha256": tar_sha256,
        }
    except BaseException as error:
        event_cleanup_error = None
        rollback_error = None
        with _ignore_sigint():
            try:
                for generated_path in [
                    event_path,
                    run_path / "research-generation.tar.gz.partial",
                    run_path / "research-generation.tar.gz",
                    run_path / "research-generation.tar.gz.sha256",
                ]:
                    if generated_path.exists():
                        generated_path.unlink()
            except Exception as cleanup_error:
                event_cleanup_error = cleanup_error
            try:
                _rollback_moves(journal)
            except Exception as caught_rollback_error:
                rollback_error = caught_rollback_error
        if rollback_error is not None:
            raise RuntimeError(f"archive failed ({error}); rollback failed: {rollback_error}") from error
        if event_cleanup_error is not None:
            raise RuntimeError(
                f"archive failed ({error}); success event cleanup failed: {event_cleanup_error}"
            ) from error
        raise


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Archive the current formal research generation without deleting it."
    )
    parser.add_argument(
        "--root",
        type=Path,
        default=Path(__file__).resolve().parents[1],
        help="repository root",
    )
    parser.add_argument("--config", type=Path, default=Path("config.yaml"))
    parser.add_argument(
        "--archive-root",
        type=Path,
        default=Path("artifacts/runtime_resets/fresh_research"),
    )
    parser.add_argument("--run-id")
    parser.add_argument("--plan-only", action="store_true")
    return parser


def main(
    argv: Optional[List[str]] = None,
    detected_processes: Optional[List[Dict[str, object]]] = None,
    archive_hook: Optional[Callable[[int, int, Dict[str, object]], None]] = None,
) -> int:
    arguments = _parser().parse_args(argv)
    try:
        if arguments.plan_only:
            result = plan_generation(
                arguments.root,
                arguments.config,
                arguments.archive_root,
                arguments.run_id,
            )
            result["status"] = "plan-only"
        else:
            result = archive_generation(
                arguments.root,
                arguments.config,
                arguments.archive_root,
                arguments.run_id,
                detected_processes=detected_processes,
                archive_hook=archive_hook,
            )
    except KeyboardInterrupt:
        print("archive interrupted; original files restored", file=sys.stderr)
        return 130
    except Exception as error:
        print(f"archive refused: {error}", file=sys.stderr)
        return 1
    if arguments.plan_only:
        print("FRESH RESEARCH ARCHIVE PLAN")
        print(f"generation: {result['generation_id']}")
        print(f"archive:    {result['archive_path']}")
        print(f"files:      {result['file_count']}")
        print(f"bytes:      {result['total_bytes']}")
        print("inventory:")
        for record in result["files"]:
            print(f"  {record['source']}  ({record['size']} bytes)")
    else:
        print("FRESH RESEARCH ARCHIVE VERIFIED")
        print(f"generation: {result['generation_id']}")
        print(f"archive:    {result['archive_path']}")
        print(f"files:      {result['file_count']}")
        print(f"bytes:      {result['total_bytes']}")
        print(f"tarball:    {result['tarball_path']}")
        print(f"sha256:     {result['tarball_sha256']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
