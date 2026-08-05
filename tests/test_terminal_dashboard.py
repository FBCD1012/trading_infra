import importlib.util
import io
import sys
import unittest
from pathlib import Path
from unittest import mock


MODULE_PATH = Path(__file__).resolve().parents[1] / "scripts/lib/terminal_dashboard.py"
SPEC = importlib.util.spec_from_file_location("terminal_dashboard", MODULE_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"cannot load terminal dashboard module: {MODULE_PATH}")
terminal_dashboard = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(terminal_dashboard)


def marker_is_outside_frames(payload: bytes, marker: bytes) -> bool:
    marker_index = payload.index(marker)
    cursor = 0
    while True:
        frame_start = payload.find(terminal_dashboard.CURSOR_SAVE, cursor)
        if frame_start < 0:
            return True
        frame_end = payload.find(terminal_dashboard.CURSOR_RESTORE, frame_start)
        if frame_end < 0:
            return False
        if frame_start <= marker_index <= frame_end:
            return False
        cursor = frame_end + len(terminal_dashboard.CURSOR_RESTORE)


class LineBufferTests(unittest.TestCase):
    def test_returns_only_complete_ordered_records_from_fragmented_chunks(self):
        buffer = terminal_dashboard.LineBuffer()

        self.assertEqual(buffer.feed(b"\x1b[38;5"), [])
        self.assertEqual(buffer.feed(b";40m[MARKET] STREAMS"), [])
        self.assertEqual(
            buffer.feed(b" ARMED\x1b[0m\n[Poly] 5m Down"),
            [b"\x1b[38;5;40m[MARKET] STREAMS ARMED\x1b[0m\n"],
        )
        self.assertEqual(
            buffer.feed(b" 64.5%\n[\xe4\xbf\x9d\xe6\xb4\xbb]"),
            [b"[Poly] 5m Down 64.5%\n"],
        )
        self.assertEqual(buffer.flush(), b"[\xe4\xbf\x9d\xe6\xb4\xbb]")
        self.assertEqual(buffer.flush(), b"")


class DashboardWriterTests(unittest.TestCase):
    def test_signal_forwarding_targets_only_the_child_owner_pid(self):
        process = mock.Mock()
        process.pid = 4242
        process.poll.return_value = None

        with mock.patch.object(terminal_dashboard.os, "kill") as kill:
            with mock.patch.object(terminal_dashboard.os, "killpg") as killpg:
                terminal_dashboard._forward_signal(process, terminal_dashboard.signal.SIGINT)

        kill.assert_called_once_with(4242, terminal_dashboard.signal.SIGINT)
        killpg.assert_not_called()

    def test_runtime_records_are_never_written_inside_brand_frames(self):
        output = io.BytesIO()
        writer = terminal_dashboard.DashboardWriter(output, rows=32, columns=120)

        writer.write_frame(0)
        writer.write_record(b"[MARKET] STREAMS ARMED\n")
        writer.write_frame(1)

        payload = output.getvalue()
        self.assertEqual(payload.count(terminal_dashboard.CURSOR_SAVE), 2)
        self.assertEqual(payload.count(terminal_dashboard.CURSOR_RESTORE), 2)
        self.assertTrue(marker_is_outside_frames(payload, b"[MARKET] STREAMS ARMED"))

    def test_child_records_are_serialized_and_exit_status_is_preserved(self):
        output = io.BytesIO()
        child = (
            "import os,time; "
            "os.write(1,b'[MARKET] STREAMS'); time.sleep(0.015); "
            "os.write(1,b' ARMED\\n[Poly] 5m Down'); time.sleep(0.015); "
            "os.write(1,b' 64.5%\\n[HEARTBEAT] DATA OK\\n'); time.sleep(0.015); "
            "raise SystemExit(7)"
        )

        status = terminal_dashboard.run_dashboard(
            [sys.executable, "-c", child],
            output,
            rows=32,
            columns=120,
            frame_interval=0.005,
        )

        payload = output.getvalue()
        markers = [
            b"[MARKET] STREAMS ARMED",
            b"[Poly] 5m Down 64.5%",
            b"[HEARTBEAT] DATA OK",
        ]
        self.assertEqual(status, 7)
        self.assertEqual(sorted(payload.index(marker) for marker in markers), [payload.index(marker) for marker in markers])
        for marker in markers:
            self.assertTrue(marker_is_outside_frames(payload, marker))

    def test_normal_completion_restores_terminal_exactly_once(self):
        output = io.BytesIO()

        status = terminal_dashboard.run_dashboard(
            [sys.executable, "-c", "print('done')"],
            output,
            rows=24,
            columns=80,
            frame_interval=0.005,
        )

        payload = output.getvalue()
        self.assertEqual(status, 0)
        self.assertEqual(payload.count(terminal_dashboard.TERMINAL_RESTORE), 1)
        self.assertTrue(payload.endswith(terminal_dashboard.TERMINAL_RESTORE))


if __name__ == "__main__":
    unittest.main()
