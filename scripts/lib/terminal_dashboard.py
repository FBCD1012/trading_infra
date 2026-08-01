#!/usr/bin/env python3
"""Single-writer animated terminal dashboard for trading_system services."""

from __future__ import annotations

import argparse
import os
import selectors
import shutil
import signal
import subprocess
import sys
import time
from typing import BinaryIO, List, Mapping, Optional, Sequence


CURSOR_SAVE = b"\x1b7"
CURSOR_RESTORE = b"\x1b8"
RESET = b"\x1b[0m"
CLEAR_LINE = b"\x1b[2K"
TERMINAL_ENTER = b"\x1b[?1049h\x1b[2J\x1b[H\x1b[?25l"
TERMINAL_RESTORE = b"\x1b[r\x1b[25m\x1b[0m\x1b[?25h\x1b[?1049l"

PHOSPHOR_BRIGHT = "1;38;5;48"
PHOSPHOR = "38;5;40"
METADATA = "38;5;65"
SWEEP_BACKGROUND = "38;5;22"
SWEEP_OUTER = "38;5;28"
SWEEP_INNER = "38;5;40"
SWEEP_PEAK = "1;38;5;48"

BRAND_LINES = (
    "    ______ ____  ______ ____",
    "   / ____// __ )/ ____// __ \\",
    "  / /_   / __  / /    / / / /",
    " / __/  / /_/ / /___ / /_/ /",
    "/_/    /_____/\\____/ /_____/",
    "",
    "        FBCD // EVENT HORIZON",
    "   ALPHA + SETTLEMENT CONTROL SYSTEM",
)


class LineBuffer:
    """Turn arbitrary child-output chunks into complete ordered records."""

    def __init__(self) -> None:
        self._pending = bytearray()

    def feed(self, chunk: bytes) -> List[bytes]:
        self._pending.extend(chunk)
        records: List[bytes] = []
        while True:
            newline = self._pending.find(b"\n")
            if newline < 0:
                return records
            end = newline + 1
            records.append(bytes(self._pending[:end]))
            del self._pending[:end]

    def flush(self) -> bytes:
        record = bytes(self._pending)
        self._pending.clear()
        return record


def _ansi(code: str) -> bytes:
    return f"\x1b[{code}m".encode("ascii")


def _cursor(row: int, column: int = 1) -> bytes:
    return f"\x1b[{row};{column}H".encode("ascii")


def _sweep_color(column: int, phase: int) -> str:
    phase %= 56
    center = phase * 400 // 56
    position = column * 10
    distance = abs(position - center)
    distance = min(distance, 400 - distance)
    if distance <= 10:
        return SWEEP_PEAK
    if distance <= 35:
        return SWEEP_INNER
    if distance <= 60:
        return SWEEP_OUTER
    return SWEEP_BACKGROUND


class DashboardWriter:
    """The sole owner of all bytes written to the interactive terminal."""

    def __init__(self, stream: BinaryIO, rows: int, columns: int) -> None:
        self.stream = stream
        self.rows = max(rows, 12)
        self.columns = max(columns, 40)
        self._restored = False

    def _write(self, payload: bytes) -> None:
        self.stream.write(payload)
        self.stream.flush()

    def write_frame(self, phase: int) -> None:
        parts = [CURSOR_SAVE]
        for row_index, line in enumerate(BRAND_LINES):
            parts.extend((_cursor(row_index + 1), CLEAR_LINE))
            if row_index == 5:
                parts.append(RESET)
                continue
            if row_index == 7:
                parts.extend((_ansi(METADATA), line.encode("utf-8"), RESET))
                continue

            previous_code = ""
            for column, character in enumerate(line):
                code = _sweep_color(column, phase)
                if code != previous_code:
                    parts.append(_ansi(code))
                    previous_code = code
                parts.append(character.encode("utf-8"))
            parts.append(RESET)
        parts.append(CURSOR_RESTORE)
        self._write(b"".join(parts))

    def enter(self) -> None:
        self._write(TERMINAL_ENTER)
        self.write_frame(0)
        self._write(f"\x1b[10;{self.rows}r\x1b[10;1H\x1b[?25h".encode("ascii"))

    def write_record(self, record: bytes) -> None:
        self._write(record)

    def restore(self) -> None:
        if self._restored:
            return
        self._restored = True
        self._write(TERMINAL_RESTORE)


def _forward_signal(process: subprocess.Popen[bytes], signum: int) -> None:
    if process.poll() is not None:
        return
    try:
        os.killpg(process.pid, signum)
    except ProcessLookupError:
        pass


def run_dashboard(
    command: Sequence[str],
    stream: BinaryIO,
    *,
    rows: int,
    columns: int,
    frame_interval: float = 0.125,
    child_env: Optional[Mapping[str, str]] = None,
) -> int:
    """Run a command behind the one-writer animated dashboard."""

    if not command:
        raise ValueError("dashboard child command is required")

    environment = os.environ.copy()
    environment["FBCD_DASHBOARD_CHILD"] = "1"
    environment.setdefault("FORCE_COLOR", "1")
    if child_env:
        environment.update(child_env)

    process = subprocess.Popen(
        list(command),
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        env=environment,
        start_new_session=True,
        bufsize=0,
    )
    if process.stdout is None:
        raise RuntimeError("dashboard child stdout pipe is unavailable")

    writer = DashboardWriter(stream, rows=rows, columns=columns)
    line_buffer = LineBuffer()
    selector = selectors.DefaultSelector()
    selector.register(process.stdout, selectors.EVENT_READ)
    frame_interval = max(0.005, frame_interval)
    phase = 1
    next_frame = time.monotonic() + frame_interval
    pipe_open = True
    previous_handlers = {}

    def handle_signal(signum: int, _frame: object) -> None:
        _forward_signal(process, signum)

    for signum in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        previous_handlers[signum] = signal.getsignal(signum)
        signal.signal(signum, handle_signal)

    try:
        writer.enter()
        while pipe_open or process.poll() is None:
            timeout = max(0.0, next_frame - time.monotonic())
            events = selector.select(timeout)
            for key, _mask in events:
                chunk = os.read(key.fd, 65_536)
                if not chunk:
                    selector.unregister(process.stdout)
                    pipe_open = False
                    continue
                for record in line_buffer.feed(chunk):
                    writer.write_record(record)

            now = time.monotonic()
            if now >= next_frame:
                writer.write_frame(phase)
                phase = (phase + 1) % 56
                next_frame = now + frame_interval

        final_record = line_buffer.flush()
        if final_record:
            writer.write_record(final_record)
        return process.wait()
    finally:
        selector.close()
        if process.poll() is None:
            _forward_signal(process, signal.SIGTERM)
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                _forward_signal(process, signal.SIGKILL)
                process.wait()
        process.stdout.close()
        for signum, previous_handler in previous_handlers.items():
            signal.signal(signum, previous_handler)
        writer.restore()


def main(argv: Optional[Sequence[str]] = None) -> int:
    parser = argparse.ArgumentParser(
        description="Render the continuous FBCD header above serialized child output."
    )
    parser.add_argument("command", nargs=argparse.REMAINDER)
    arguments = parser.parse_args(argv)
    command = list(arguments.command)
    if command and command[0] == "--":
        command.pop(0)
    if not command:
        parser.error("a child command is required after --")

    size = shutil.get_terminal_size(fallback=(120, 40))
    try:
        frame_interval = float(os.environ.get("FBCD_SWEEP_FRAME_SEC", "0.125"))
    except ValueError:
        frame_interval = 0.125
    return run_dashboard(
        command,
        sys.stdout.buffer,
        rows=size.lines,
        columns=size.columns,
        frame_interval=frame_interval,
    )


if __name__ == "__main__":
    raise SystemExit(main())
