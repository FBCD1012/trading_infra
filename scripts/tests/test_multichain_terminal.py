"""Actual release CLI against a local unavailable-source fixture, never Binance."""
import http.server
import json
import os
from pathlib import Path
import pty
import select
import signal
import subprocess
import tempfile
import threading
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
BINARY = ROOT / "target/release/shock_candidate_oos"
ARTIFACT = ROOT / "artifacts/research_runs/shock_response_exhaustion_20260618_0916_03/frozen_exhaustion_candidate_v2.json"


class Unavailable(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_error(503)
    def log_message(self, *args):
        pass


@unittest.skipUnless(BINARY.exists() and ARTIFACT.exists(), "build release CLI first")
class TerminalProjection(unittest.TestCase):
    def test_real_cli_refreshes_report_in_place_even_without_legacy_source(self):
        with tempfile.TemporaryDirectory(prefix="multichain-tty-") as directory:
            root = Path(directory)
            report = root / "collection.json"
            def publish(count):
                counts=lambda n: dict(settled=n,pending=2,rejected=3,flat=0,unavailable=0)
                tmp=root/"next.json"
                tmp.write_text(json.dumps(dict(schema_version="continuous_depth_collection.v2",
                    progress_protocol="training_sample_progress.v1",actionable=False,
                    updated_at_ms=int(time.time()*1000),runtime_status="COLLECTING",
                    training_progress=dict(trade=counts(count),continuous=counts(8)),
                    process_progress=dict(schema_version="wall_process_progress.v1",load_state="READY",
                        loaded=12,paired=7+(count-31),pending=3-(count-31),rejected=1,pair_rejected=2,
                        legacy_without_process=40,latest_reason=None),
                    entry_wall_progress=dict(schema_version="entry_wall_live.v1",settled=4,pending=1,
                        rejected=2,wall_eligible=7,duplicate_trades=0,latest=None,latest_rejection=None))))
                tmp.replace(report)
            publish(31)
            server=http.server.ThreadingHTTPServer(("127.0.0.1",0),Unavailable)
            worker=threading.Thread(target=server.serve_forever,daemon=True);worker.start()
            master,slave=pty.openpty()
            child=subprocess.Popen([str(BINARY),"--artifact",str(ARTIFACT),"--output-dir",str(root/"oos"),
                "--continuous-collection-report",str(report),"--liquidity-url",
                f"http://127.0.0.1:{server.server_port}/snapshot"],stdout=slave,stderr=slave,
                env=dict(os.environ,TRADING_RUNTIME_ROOT=str(root),TRADING_OBSERVABILITY_TERMINAL="0"),
                start_new_session=True)
            os.close(slave)
            captured=bytearray()
            def until(text):
                deadline=time.monotonic()+8
                while text.encode() not in captured and time.monotonic()<deadline:
                    if select.select([master],[],[],.2)[0]:
                        try: captured.extend(os.read(master,65536))
                        except OSError: break
                self.assertIn(text.encode(),captured,captured.decode(errors="replace"))
            try:
                until("31/1000");until("连续半径");until("8/1000")
                until("过程样本");until("加载完成");until("可训练7")
                until("入场后10m");until("已结算4")
                publish(32);until("32/1000");until("可训练8")
                self.assertIn(b"\x1b[1A",captured)
                self.assertIn(b"\x1b[?7l",captured)
                self.assertIn(b"\x1b[?7h",captured)
                child.send_signal(signal.SIGINT)
                self.assertEqual(child.wait(timeout=5),0)
                self.assertFalse((root/"oos/runtime.lock").exists())
            finally:
                if child.poll() is None:
                    child.kill();child.wait()
                os.close(master);server.shutdown();server.server_close();worker.join()


if __name__ == "__main__": unittest.main()
