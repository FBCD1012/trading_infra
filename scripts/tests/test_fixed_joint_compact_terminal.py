"""Local-only PTY regression: 503 fixture, no exchange or live producer."""
import http.server
import gzip
import json
import os
import pty
import select
import signal
import subprocess
import tempfile
import threading
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BINARY = Path(os.environ.get("JOINT_COMPACT_BINARY", ROOT / "target/release/fixed_joint_probability_oos"))
ARTIFACT = ROOT / "artifacts/research/v3_full_dynamic_live_20261005_v1/model.json"


class UnavailableSource(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(503)
        self.end_headers()

    def log_message(self, *args):
        pass


@unittest.skipUnless(BINARY.exists() and ARTIFACT.exists(), "requires local frozen bundle and collector")
class CompactTerminalTests(unittest.TestCase):
    def test_five_row_redraw_and_ctrl_c_without_market_collection(self):
        self.assert_panel(False)

    def test_collection_sample_loading_panel_and_ctrl_c(self):
        self.assert_panel(True)

    def assert_panel(self, collection):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), UnavailableSource)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        master, slave = pty.openpty()
        proc = None
        try:
            with tempfile.TemporaryDirectory(prefix="joint-panel-fixture-") as tmp:
                env = dict(os.environ, TRADING_RUNTIME_ROOT=tmp, NO_PROXY="127.0.0.1,localhost")
                # Direct invocation must own the panel even without launcher overrides.
                env.pop("TRADING_OBSERVABILITY_TERMINAL", None)
                env.pop("TRADING_OBSERVABILITY_DIR", None)
                url = f"http://127.0.0.1:{server.server_port}"
                command = [
                    str(BINARY), "--artifact", str(ARTIFACT), "--output-dir", str(Path(tmp)/"oos"),
                    "--liquidity-url", url+"/v1/liquidity/snapshot", "--wall-url", url+"/v2/liquidity/snapshot",
                ]
                if collection:
                    command.append("--collect-continuous-depth")
                proc = subprocess.Popen(command, stdout=slave, stderr=slave, env=env, cwd=ROOT)
                os.close(slave)
                slave = None
                output = bytearray()

                def read_until(done, seconds):
                    deadline = time.monotonic()+seconds
                    while time.monotonic() < deadline:
                        if done():
                            return
                        if select.select([master], [], [], .1)[0]:
                            try:
                                chunk = os.read(master, 65536)
                            except OSError:
                                return
                            if not chunk:
                                return
                            output.extend(chunk)

                cursor_up = b"\x1b[5A" if collection else b"\x1b[4A"
                read_until(lambda: output.count(cursor_up) >= 2, 6)
                text = output.decode(errors="replace")
                labels = ["采集 ", "深度 ", "联合 ", "半径 ", "过程样本", "入场后10m"] if collection else ["预测  ", "原因  ", "上次  ", "评估  ", "状态  "]
                for label in labels:
                    self.assertIn(label, text)
                if collection:
                    self.assertIn("[样本] 加载中", text)
                    self.assertIn("已加载0", text)
                    self.assertIn("可训练0", text)
                self.assertGreaterEqual(output.count(cursor_up), 2)
                self.assertNotIn("【累计OOS", text)
                self.assertNotIn("[运行]", text)
                self.assertNotIn(" · module.", text)
                started = time.monotonic()
                proc.send_signal(signal.SIGINT)
                read_until(lambda: proc.poll() is not None, 5)
                proc.wait(timeout=1)
                # Drain bytes already queued after process exit.
                read_until(lambda: False, .2)
                self.assertEqual(proc.returncode, 0, output.decode(errors="replace"))
                self.assertLess(time.monotonic()-started, 5)
                self.assertIn("STOPPED" if collection else "已停止", output.decode())
                self.assertTrue(output.endswith(b"\x1b[?7h\r\n") or output.endswith(b"\x1b[?7h\n"))
                if collection:
                    collection_report = json.loads((Path(tmp)/"oos/continuous_depth/report.json").read_text())
                    self.assertEqual(collection_report["runtime_status"], "STOPPED")
                    self.assertEqual(collection_report["process_progress"]["loaded"], 0)
                    self.assertEqual(collection_report["process_progress"]["paired"], 0)
                else:
                    report = json.loads((Path(tmp)/"oos/report.json").read_text())
                    self.assertEqual(report["predictions"], 0)
                    self.assertEqual(report["settlements"], 0)
                traces = []
                for path in (Path(tmp)/"logs/observability").rglob("*.jsonl*"):
                    if path.name.endswith(".gz"):
                        with gzip.open(path, "rt") as stream:
                            traces.append(stream.read())
                    elif path.name.endswith(".jsonl"):
                        traces.append(path.read_text())
                self.assertIn('"module.registered"', "\n".join(traces))
        finally:
            if proc is not None and proc.poll() is None:
                proc.send_signal(signal.SIGINT)
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()  # only this disposable fixture, never live writers
                    proc.wait(timeout=3)
            os.close(master)
            if slave is not None:
                os.close(slave)
            server.shutdown()
            server.server_close()


if __name__ == "__main__":
    unittest.main()
