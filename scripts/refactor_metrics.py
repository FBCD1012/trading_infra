#!/usr/bin/env python3
"""Reproducible source-size audit for the project-structure refactor.

The production metric counts physical Rust lines under src/ and crates/, excludes
standalone test paths/files, and excludes conventional inline `#[cfg(test)] mod
tests { ... }` blocks. Comments remain counted so the metric cannot be improved by
deleting documentation. The same implementation evaluates the worktree and a Git
recovery revision.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import sys


SCHEMA_VERSION = "refactor-source-metrics.v1"
SOURCE_ROOTS = ("src", "crates")
TEST_FILE_NAMES = {"test.rs", "tests.rs"}
SOURCE_OWNERS = (
    "root",
    "trading_core",
    "trading_infra",
    "trading_runtime",
    "trading_research",
)


def git(root: Path, *args: str) -> bytes:
    process = subprocess.run(
        ["git", *args], cwd=root, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    )
    if process.returncode != 0:
        raise RuntimeError(process.stderr.decode("utf-8", errors="replace").strip())
    return process.stdout


def is_rust_source(path: str) -> bool:
    candidate = PurePosixPath(path)
    return (
        candidate.suffix == ".rs"
        and candidate.parts
        and candidate.parts[0] in SOURCE_ROOTS
    )


def is_standalone_test(path: str) -> bool:
    candidate = PurePosixPath(path)
    return "tests" in candidate.parts or candidate.name in TEST_FILE_NAMES


def source_owner(path: str) -> str:
    if path.startswith("crates/trading-core/"):
        return "trading_core"
    if path.startswith("crates/trading-infra/"):
        return "trading_infra"
    if path.startswith("crates/trading-runtime/"):
        return "trading_runtime"
    if path.startswith("crates/trading-research/"):
        return "trading_research"
    return "root"


def current_sources(root: Path) -> dict[str, str]:
    sources: dict[str, str] = {}
    for source_root in SOURCE_ROOTS:
        base = root / source_root
        if not base.exists():
            continue
        for path in sorted(base.rglob("*.rs")):
            relative = path.relative_to(root).as_posix()
            sources[relative] = path.read_text(encoding="utf-8")
    return sources


def revision_sources(root: Path, revision: str) -> dict[str, str]:
    git(root, "rev-parse", "--verify", f"{revision}^{{commit}}")
    paths = git(root, "ls-tree", "-r", "--name-only", revision, "--", *SOURCE_ROOTS)
    sources: dict[str, str] = {}
    for path in paths.decode("utf-8").splitlines():
        if is_rust_source(path):
            sources[path] = git(root, "show", f"{revision}:{path}").decode("utf-8")
    return sources


def brace_delta(line: str) -> int:
    """Count structural braces while ignoring quoted text and line comments."""
    delta = 0
    quote: str | None = None
    escaped = False
    index = 0
    while index < len(line):
        character = line[index]
        if quote is not None:
            if escaped:
                escaped = False
            elif character == "\\":
                escaped = True
            elif character == quote:
                quote = None
        elif character in {'"', "'"}:
            quote = character
        elif character == "/" and index + 1 < len(line) and line[index + 1] == "/":
            break
        elif character == "{":
            delta += 1
        elif character == "}":
            delta -= 1
        index += 1
    return delta


def production_line_count(source: str) -> int:
    lines = source.splitlines()
    included = [True] * len(lines)
    index = 0
    while index < len(lines):
        if lines[index].strip() != "#[cfg(test)]":
            index += 1
            continue
        item = index + 1
        while item < len(lines) and (
            not lines[item].strip() or lines[item].lstrip().startswith("#[")
        ):
            item += 1
        if item >= len(lines) or "mod tests" not in lines[item]:
            index += 1
            continue
        depth = 0
        opened = False
        end = item
        while end < len(lines):
            depth += brace_delta(lines[end])
            opened = opened or "{" in lines[end]
            if opened and depth <= 0:
                break
            end += 1
        for skipped in range(index, min(end + 1, len(lines))):
            included[skipped] = False
        index = end + 1
    return sum(included)


def summarize(revision: str, sources: dict[str, str]) -> dict[str, object]:
    raw_lines = sum(len(source.splitlines()) for source in sources.values())
    standalone_test_lines = sum(
        len(source.splitlines())
        for path, source in sources.items()
        if is_standalone_test(path)
    )
    per_file = {
        path: production_line_count(source)
        for path, source in sources.items()
        if not is_standalone_test(path)
    }
    oversized = [
        {"path": path, "production_lines": lines}
        for path, lines in sorted(per_file.items(), key=lambda item: (-item[1], item[0]))
        if lines > 800
    ]
    owners = {owner: 0 for owner in SOURCE_OWNERS}
    for path, lines in per_file.items():
        owners[source_owner(path)] += lines
    return {
        "revision": revision,
        "rust_files": len(sources),
        "raw_rust_lines": raw_lines,
        "standalone_test_lines": standalone_test_lines,
        "production_lines": sum(per_file.values()),
        "owners": owners,
        "oversized_file_count": len(oversized),
        "oversized_files": oversized,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", default="pre-refactor-20260817")
    parser.add_argument("--format", choices=("text", "json"), default="text")
    arguments = parser.parse_args()
    root = Path(__file__).resolve().parent.parent

    try:
        current = summarize("HEAD", current_sources(root))
        baseline = summarize(
            arguments.baseline, revision_sources(root, arguments.baseline)
        )
    except (OSError, RuntimeError, UnicodeError) as error:
        print(f"refactor metrics failed: {error}", file=sys.stderr)
        return 1

    report = {
        "schema_version": SCHEMA_VERSION,
        "metric_policy": {
            "roots": list(SOURCE_ROOTS),
            "counts_comments": True,
            "excludes_standalone_tests": True,
            "excludes_inline_cfg_test_modules": True,
            "oversized_threshold": 800,
        },
        "current": current,
        "baseline": baseline,
        "change": {
            "production_lines": current["production_lines"]
            - baseline["production_lines"],
            "raw_rust_lines": current["raw_rust_lines"] - baseline["raw_rust_lines"],
            "oversized_file_count": current["oversized_file_count"]
            - baseline["oversized_file_count"],
        },
    }
    if arguments.format == "json":
        json.dump(report, sys.stdout, ensure_ascii=False, indent=2, sort_keys=True)
        print()
    else:
        print(f"metric={SCHEMA_VERSION}")
        print(
            "current production={production_lines} raw={raw_rust_lines} "
            "oversized={oversized_file_count}".format(**current)
        )
        print(
            "baseline({revision}) production={production_lines} raw={raw_rust_lines} "
            "oversized={oversized_file_count}".format(**baseline)
        )
        print(
            "change production={production_lines:+d} raw={raw_rust_lines:+d} "
            "oversized={oversized_file_count:+d}".format(**report["change"])
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
