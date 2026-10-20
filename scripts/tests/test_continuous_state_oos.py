"""Isolated OOS sidecar lifecycle tests; no market connections or shared process signals."""
import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / "target/release/continuous_state_filtered_oos"
MODEL = ROOT / "artifacts/research/continuous_trade_state_gate_20261012_v1"


@unittest.skipUnless(BINARY.exists() and MODEL.exists(), "requires built sidecar and frozen model")
class SidecarLifecycle(unittest.TestCase):
    def test_ctrl_c_lock_and_no_shared_source_mutation(self):
        with tempfile.TemporaryDirectory(prefix="state-oos-lifecycle-") as temp:
            temp = Path(temp)
            source = temp / "source"
            source.mkdir()
            identity = (ROOT / "logs/continuous_depth_collection_v3/continuous_depth/identity.json").read_bytes()
            (source / "identity.json").write_bytes(identity)
            now = int(time.time() * 1000)
            report = json.dumps({"schema_version": "continuous_depth_collection.v2", "actionable": False,
                                 "runtime_status": "COLLECTING", "updated_at_ms": now,
                                 "stats": {"last_receipt_ms": now}}).encode()
            (source / "report.json").write_bytes(report)
            env = dict(os.environ, TRADING_RUNTIME_ROOT=str(temp))
            cmd = [str(BINARY), "--model-dir", str(MODEL), "--collection", str(source), "--output-dir", str(temp / "oos")]
            master, slave = pty.openpty()
            proc = subprocess.Popen(cmd, stdout=slave, stderr=slave, cwd=ROOT, env=env)
            # macOS discards unread PTY bytes when the final slave closes. Keep
            # our descriptor until the child's final frame has been drained.
            output = bytearray()
            try:
                limit = time.monotonic() + 10
                while "仅研究" not in output.decode(errors="replace") and time.monotonic() < limit:
                    if select.select([master], [], [], .1)[0]:
                        output.extend(os.read(master, 65536))
                self.assertIn("仅研究", output.decode(errors="replace"))
                duplicate = subprocess.run(cmd, capture_output=True, env=env, cwd=ROOT, timeout=10)
                self.assertNotEqual(duplicate.returncode, 0)
                self.assertIn(b"already running", duplicate.stderr)
                started = time.monotonic()
                proc.send_signal(signal.SIGINT)
                self.assertEqual(proc.wait(timeout=5), 0)
                self.assertLess(time.monotonic() - started, 5)
                while select.select([master], [], [], .1)[0]:
                    try:
                        chunk = os.read(master, 65536)
                    except OSError:
                        break
                    if not chunk:
                        break
                    output.extend(chunk)
                self.assertIn("STOPPED｜OOS已停止", output.decode(errors="replace"))
                self.assertNotIn("观望", output.decode(errors="replace"))
                stopped = json.loads((temp / "oos/report.json").read_text())
                self.assertEqual(stopped["status"], "STOPPED")
                self.assertEqual(stopped["predictions"], 0)
                self.assertIsNone(stopped["session"]["active_opportunity"])
                self.assertEqual((source / "identity.json").read_bytes(), identity)
                self.assertEqual((source / "report.json").read_bytes(), report)
                self.assertNotIn(" · module.", output.decode(errors="replace"))
            finally:
                if proc.poll() is None:
                    proc.send_signal(signal.SIGTERM)
                    proc.wait(timeout=5)
                os.close(slave)
                os.close(master)


if __name__ == "__main__":
    unittest.main()
