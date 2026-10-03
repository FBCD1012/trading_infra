#!/usr/bin/env python3
"""No-network lifecycle tests of the prospective joint launcher."""
import os
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LAUNCHER = ROOT / "scripts/start_fixed_joint_probability_live.sh"


class FixedJointLauncherTests(unittest.TestCase):
    def test_wall_candidate_option_is_discoverable(self):
        result = subprocess.run(["bash", str(LAUNCHER), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0)
        self.assertIn("--wall-candidate", result.stdout)

    def setup_case(self, root, reused=False, failing=False):
        binaries = root / "bin"
        binaries.mkdir()
        (root / "config.yaml").write_text("dry_run: true\n")
        (root / "artifact.json").write_text("{}\n")
        if reused:
            (root / "ready").touch()
        scripts = {
            "curl": """#!/usr/bin/env bash
url="${!#}"
case "$url" in
  */v1/status)
    printf 'status\n' >> "$CASE_ROOT/status.calls"
    if [[ -f "$CASE_ROOT/cooldown.json" ]]; then cat "$CASE_ROOT/cooldown.json"; else printf '{"cooldown_until_ms":null}'; fi;;
  *18787*/v1/health) printf '{"protocol":"binance-rest-gateway-v2"}';;
  */v1/liquidity/health)
    [[ -f "$CASE_ROOT/ready" ]] || exit 7
    [[ ! -f "$CASE_ROOT/depth_bad" ]] || { printf '{"latest_execution_grade":false}';exit 0; }
    printf '{"high_confidence_ready":true,"latest_orderbook_status":"Ready","latest_execution_grade":true}';;
  */v1/liquidity/snapshot)
    [[ -f "$CASE_ROOT/ready" ]] || exit 7
    python3 -c 'import time,json,datetime,os;now=int(time.time()*1000);legacy=os.path.exists(os.environ["CASE_ROOT"]+"/legacy");body={"schema_version":"v1","symbol":"BTCUSDT","generated_at":datetime.datetime.fromtimestamp(now/1000,datetime.timezone.utc).isoformat(),"snapshot":{"is_execution_grade":False,"recent_agg_trades":[{"ts":datetime.datetime.fromtimestamp(now/1000,datetime.timezone.utc).isoformat(),"price":100,"aggregate_trade_id":123}]}};body.update({} if legacy else {"agg_trade_transport":{"schema_version":"agg_trade_transport.v1","observed_at_ms":now,"connected":True,"connected_at_ms":now-10000,"outage_started_ms":None}});print(json.dumps(body))';;
  *) exit 7;;
esac
""",
            "liquidity": """#!/usr/bin/env bash
printf '%s' "$$" > "$CASE_ROOT/liquidity.pid"
touch "$CASE_ROOT/ready"
printf 'HIDDEN UPSTREAM NOISE\n'
trap 'exit 0' TERM INT
while true; do sleep 1; done
""",
            "collector": """#!/usr/bin/env bash
for arg in "$@"; do [[ "$arg" != --validate-only ]] || exit 0; done
printf '%s\n' "$@" > "$CASE_ROOT/collector.args"
printf '%s' "$$" > "$CASE_ROOT/collector.pid"
trap 'exit 0' TERM INT
[[ "${FAIL_COLLECTOR:-0}" != 1 ]] || exit 23
while true; do sleep 1; done
""",
        }
        for name, body in scripts.items():
            path = binaries / name
            path.write_text(body)
            path.chmod(0o755)
        env = {
            **os.environ,
            "PATH": f"{binaries}:{os.environ['PATH']}",
            "CASE_ROOT": str(root),
            "TRADING_RUNTIME_ROOT": str(root),
            "FAIL_COLLECTOR": "1" if failing else "0",
        }
        command = [
            "bash", str(LAUNCHER), "--config", str(root / "config.yaml"),
            "--artifact", str(root / "artifact.json"),
            "--liquidity-binary", str(binaries / "liquidity"),
            "--collector-binary", str(binaries / "collector"),
            "--output-dir", str(root / "oos"), "--startup-timeout-sec", "3",
        ]
        return command, env

    def assert_not_running(self, path):
        if not path.exists():
            return
        status = subprocess.run(["ps", "-p", path.read_text(), "-o", "stat="],
                                capture_output=True, text=True).stdout.strip()
        self.assertTrue(not status or status.startswith("Z"), status)

    def test_cooldown_waits_then_rechecks_extended_deadline(self):
        import json
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            until = int(time.time()*1000)+2500
            (root / "cooldown.json").write_text(json.dumps({"cooldown_until_ms":until,"cooldown_reason":"http_418"}))
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                time.sleep(1)
                self.assertIsNone(proc.poll(), "cooldown must not exit with 75")
                self.assertFalse((root / "collector.pid").exists())
                self.assertEqual((root / "status.calls").read_text().count("status"), 1)
                extended=int(time.time()*1000)+4500
                (root / "cooldown.json").write_text(json.dumps({"cooldown_until_ms":extended,"cooldown_reason":"http_418"}))
                time.sleep(3)
                self.assertIsNone(proc.poll())
                self.assertFalse((root / "collector.pid").exists())
                stdout, stderr=proc.communicate(timeout=15)
                self.assertEqual(proc.returncode,23,stderr)
                self.assertIn("继续启动",stderr)
                self.assertTrue((root / "collector.pid").exists())
            finally:
                if proc.poll() is None: proc.terminate()
                proc.communicate(timeout=15)

    def test_cooldown_single_ctrl_c_exits_without_starting_sources(self):
        import json
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            command,env=self.setup_case(root)
            (root / "cooldown.json").write_text(json.dumps({"cooldown_until_ms":int(time.time()*1000)+60000,"cooldown_reason":"http_418"}))
            proc=subprocess.Popen(command,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            try:
                time.sleep(1)
                self.assertIsNone(proc.poll())
                proc.send_signal(signal.SIGINT)
                _,stderr=proc.communicate(timeout=5)
                self.assertEqual(proc.returncode,130,stderr)
                self.assertFalse((root / "collector.pid").exists())
                self.assertFalse((root / "liquidity.pid").exists())
            finally:
                if proc.poll() is None: proc.terminate()
                proc.communicate(timeout=15)

    def test_wall_candidate_arguments_and_single_sigint(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            command += ["--wall-candidate", str(root / "wall-model.json")]
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                deadline = time.monotonic() + 8
                while not (root / "collector.args").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                self.assertTrue((root / "collector.args").exists())
                args = (root / "collector.args").read_text()
                self.assertIn("--wall-candidate", args)
                self.assertIn(str(root / "wall-model.json"), args)
                self.assertIn("/v2/liquidity/snapshot", args)
                proc.send_signal(signal.SIGINT)
                _, stderr = proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, 130, stderr)
                self.assert_not_running(root / "collector.pid")
                self.assertFalse((root / "liquidity.pid").exists())
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.communicate(timeout=15)
                if proc.stdout: proc.stdout.close()
                if proc.stderr: proc.stderr.close()

    def test_owned_upstream_signal_cleanup_and_arguments(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE,
                                    stderr=subprocess.PIPE, text=True)
            try:
                deadline = time.monotonic() + 8
                while not (root / "collector.args").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                if not (root / "collector.args").exists():
                    if proc.poll() is None:
                        proc.terminate()
                    stdout, stderr = proc.communicate(timeout=15)
                    self.fail(f"consumer not started: exit={proc.returncode}, stdout={stdout}, stderr={stderr}")
                proc.send_signal(signal.SIGTERM)
                stdout, stderr = proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, 130, stderr)
                self.assertNotIn("HIDDEN UPSTREAM NOISE", stdout)
                args = (root / "collector.args").read_text()
                self.assertIn(str(root / "artifact.json"), args)
                self.assertIn("/v1/liquidity/snapshot", args)
                self.assert_not_running(root / "liquidity.pid")
                self.assert_not_running(root / "collector.pid")
            finally:
                if proc.poll() is None:
                    proc.terminate()
                    proc.communicate(timeout=15)
                if proc.stdout:
                    proc.stdout.close()
                if proc.stderr:
                    proc.stderr.close()

    def test_reuse_preserved_and_consumer_failure_propagated(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            result = subprocess.run(command, env=env, capture_output=True,
                                    text=True, timeout=15)
            self.assertEqual(result.returncode, 23, result.stderr)
            self.assertIn("[复用]", result.stdout)
            self.assertFalse((root / "liquidity.pid").exists())

    def test_upstream_failure_never_starts_consumer(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            (root / "bin/liquidity").write_text("#!/usr/bin/env bash\nexit 17\n")
            result = subprocess.run(command, env=env, capture_output=True,
                                    text=True, timeout=15)
            self.assertNotEqual(result.returncode, 0)
            self.assertFalse((root / "collector.args").exists())

    def test_trade_ready_ignores_depth_execution_grade(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "depth_bad").touch()
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)
            self.assertEqual(result.returncode, 23, result.stderr)
            self.assertIn("[复用]", result.stdout)
            self.assertFalse((root / "liquidity.pid").exists())

    def test_legacy_upstream_is_not_silently_replaced(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "legacy").touch()
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)
            self.assertEqual(result.returncode, 78, result.stderr)
            self.assertIn("agg_trade_transport", result.stderr)
            self.assertFalse((root / "liquidity.pid").exists())
            self.assertFalse((root / "collector.args").exists())


if __name__ == "__main__":
    unittest.main()
