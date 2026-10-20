"""Isolated launcher fixtures: never start market processes or touch user ledgers."""
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/start_multichain_collection_live.sh"


class MultichainLaunch(unittest.TestCase):
    def test_low_disk_never_starts_or_replaces_either_consumer(self):
        self.env["MULTICHAIN_COLLECTION_MINIMUM_FREE_BYTES"] = str(2**64 - 1)
        self.start()
        try:
            self.assertEqual(self.proc.wait(timeout=5), 78, self.log.read_text())
        except subprocess.TimeoutExpired:
            self.fail("low-disk preflight did not reject before child launch")
        self.assertEqual(self.events.read_text(), "")
        self.assertIn("CONTINUOUS_COLLECTION_LOW_DISK", self.log.read_text())

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="multichain-launch-")
        self.root = Path(self.tmp.name)
        self.events = self.root / "events"
        self.events.touch()
        self.log = self.root / "output"
        self.env = os.environ.copy()
        self.env.update(TRADING_RUNTIME_ROOT=str(self.root), MULTICHAIN_STARTUP_TIMEOUT_SEC="3",
                        MULTICHAIN_SHUTDOWN_TIMEOUT_SEC="3", FIXTURE_ROOT=str(self.root))
        self.generation_key = "model-" + "a" * 64 + "-build-" + "b" * 64
        self.env["FIXTURE_GENERATION_KEY"] = self.generation_key
        for key, role in [("MULTICHAIN_CONTINUOUS_LAUNCHER", "continuous"),
                          ("MULTICHAIN_SHOCK_LAUNCHER", "shock")]:
            p = self.root / (role + ".sh")
            p.write_text("#!/bin/bash\nexec python3 \"$FIXTURE_ROOT/fixture.py\" " + role + ' "$@"\n')
            self.env[key] = str(p)
        self.env["MULTICHAIN_COLLECTION_BINARY"] = str(self.root / "validate")
        (self.root / "validate").write_text(
            "#!/bin/bash\n"
            "for arg in \"$@\"; do\n"
            "  if [ \"$arg\" = --print-collection-generation-key ]; then\n"
            "    printf '%s\\n' \"$FIXTURE_GENERATION_KEY\"\n"
            "    exit 0\n"
            "  fi\n"
            "done\n"
            "exit 0\n"
        )
        (self.root / "validate").chmod(0o755)
        (self.root / "fixture.py").write_text('''import json,os,signal,subprocess,sys,time
from pathlib import Path
root=Path(os.environ["FIXTURE_ROOT"]); role=sys.argv[1]
if "--validate-only" in sys.argv: sys.exit(0)
def event(s):
    with (root/"events").open("a") as f: f.write(s+"\\n")
def stop(sig,frame):
    signal.signal(signal.SIGTERM,signal.SIG_IGN);signal.signal(signal.SIGINT,signal.SIG_IGN)
    event(role+"-stopping")
    time.sleep(float(os.environ.get("SLOW_STOP_SEC","0")) if role=="continuous" else 0)
    event(role+"-stopped")
    sys.exit(0)
signal.signal(signal.SIGTERM,stop);signal.signal(signal.SIGINT,stop)
event(role+"-started")
if role=="continuous":
    if os.environ.get("PERSISTENT_GATEWAY")=="1":
        gateway=subprocess.Popen([sys.executable,"-c","import time;time.sleep(60)"],close_fds=True)
        (root/"gateway.pid").write_text(str(gateway.pid))
    if os.environ.get("FAIL_COLLECTOR")=="1": sys.exit(7)
    if os.environ.get("NO_READY")!="1":
        output=Path(sys.argv[sys.argv.index("--output-dir")+1])
        event("continuous-output="+str(output))
        path=output/"continuous_depth/report.json"
        path.parent.mkdir(parents=True,exist_ok=True)
        event("continuous-ready")
        path.write_text(json.dumps({"schema_version":"continuous_depth_collection.v2",
          "progress_protocol":"training_sample_progress.v1","collector_pid":os.getpid(),
          "updated_at_ms":int(time.time()*1000),"runtime_status":"COLLECTING","actionable":False,
          "training_progress":{"trade":{"settled":1,"pending":0,"rejected":0,"flat":0,"unavailable":0},
          "continuous":{"settled":1,"pending":0,"rejected":0,"flat":0,"unavailable":0}}}))
    if os.environ.get("FAIL_AFTER_READY")=="1":
        time.sleep(2)
        print("Error: PROCESS_WORKER_TEST_FAILURE",flush=True)
        sys.exit(17)
else:
    event("shutdown-owner="+os.environ.get("PROCESS_STOP_REPORT_OWNER",""))
    event("report="+os.environ.get("SHOCK_OOS_CONTINUOUS_REPORT",""))
    if os.environ.get("FAIL_SHOCK")=="1": sys.exit(9)
while True: time.sleep(.05)
''')
        self.proc = None

    def tearDown(self):
        if self.proc is not None and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)
            try: self.proc.wait(timeout=6)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid,signal.SIGKILL)
                self.proc.wait()
        # The isolated test owns the entire new process group, even if its
        # coordinator exited first. Never leave failed-fixture children behind.
        if self.proc is not None:
            try: os.killpg(self.proc.pid, signal.SIGKILL)
            except ProcessLookupError: pass
        self.tmp.cleanup()

    def start(self):
        self.output = self.log.open("wb")
        self.addCleanup(self.output.close)
        self.proc = subprocess.Popen(["bash",str(SCRIPT)],env=self.env,stdout=self.output,
                                     stderr=subprocess.STDOUT,start_new_session=True)

    def wait_event(self,expected):
        # This is the test harness backstop, not the launcher's 3-second
        # readiness deadline. Preflight process discovery happens before it.
        deadline=time.monotonic()+20
        while time.monotonic()<deadline:
            if self.events.exists() and expected in self.events.read_text(): return
            if self.proc.poll() is not None: break
            time.sleep(.05)
        self.fail(self.log.read_text())

    def test_shared_start_order_and_one_interrupt_owned_cleanup(self):
        self.start(); self.wait_event("shock-started")
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=8),130,self.log.read_text())
        rows=self.events.read_text().splitlines()
        self.assertLess(rows.index("continuous-ready"),rows.index("shock-started"))
        self.assertLess(rows.index("shock-stopped"),rows.index("continuous-stopped"))
        self.assertIn("report="+str(self.root/"logs/continuous_collection_registry_v1.json"),rows)

    def test_default_identity_uses_immutable_generation_and_preserves_legacy(self):
        legacy = self.root / "logs/continuous_depth_collection_v3/continuous_depth/report.json"
        legacy.parent.mkdir(parents=True)
        legacy_bytes = b'{"legacy":true}\n'
        legacy.write_bytes(legacy_bytes)
        self.start(); self.wait_event("shock-started")
        rows = self.events.read_text().splitlines()
        expected = self.root / "logs/continuous_depth_collection_generations" / self.generation_key
        self.assertIn("continuous-output=" + str(expected), rows)
        registry = json.loads((self.root / "logs/continuous_collection_registry_v1.json").read_text())
        self.assertEqual(
            Path(registry["current_report"]),
            (expected / "continuous_depth/report.json").resolve(),
        )
        self.assertEqual(legacy.read_bytes(), legacy_bytes)
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=8), 130, self.log.read_text())

    def test_explicit_collection_directory_remains_authoritative(self):
        custom = self.root / "custom-collection"
        self.env["MULTICHAIN_COLLECTION_DIR"] = str(custom)
        self.start(); self.wait_event("shock-started")
        rows = self.events.read_text().splitlines()
        self.assertIn("continuous-output=" + str(custom), rows)
        self.assertIn(
            "report=" + str(custom / "continuous_depth/report.json"),
            rows,
        )
        self.assertFalse((self.root / "logs/continuous_collection_registry_v1.json").exists())
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=8), 130, self.log.read_text())

    def test_outer_completion_waits_for_last_coordinator_and_ignores_repeat_interrupt(self):
        self.env["SLOW_STOP_SEC"]="2"
        self.env["MULTICHAIN_SHUTDOWN_TIMEOUT_SEC"]="6"
        self.start(); self.wait_event("shock-started")
        self.proc.send_signal(signal.SIGINT)
        self.wait_event("continuous-stopping")
        self.assertNotIn("所有自有进程已安全退出",self.log.read_text())
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=8),130,self.log.read_text())
        self.assertIn("shutdown-owner=outer",self.events.read_text())
        self.assertEqual(self.log.read_text().count("所有自有进程已安全退出"),1)
        self.assertIn("continuous-stopped",self.events.read_text())

    def test_failed_collector_never_starts_old_cli(self):
        self.env["FAIL_COLLECTOR"]="1";self.start()
        self.assertEqual(self.proc.wait(timeout=7),7,self.log.read_text())
        self.assertNotIn("shock-started",self.events.read_text())

    def test_failed_but_exited_collector_is_not_reported_as_still_stopping(self):
        self.env["FAIL_COLLECTOR"]="1";self.start()
        self.assertEqual(self.proc.wait(timeout=7),7,self.log.read_text())
        output=self.log.read_text()
        self.assertIn("[停止完成·有异常]",output)
        self.assertIn("退出码=7",output)
        self.assertNotIn("[停止未完成]",output)
        self.assertNotIn("所有自有进程已安全退出",output)

    def test_late_collector_failure_surfaces_reason_once_and_stops_consumers(self):
        self.env["FAIL_AFTER_READY"]="1";self.start();self.wait_event("shock-started")
        self.assertEqual(self.proc.wait(timeout=10),17,self.log.read_text())
        self.assertEqual(self.log.read_text().count("Error: PROCESS_WORKER_TEST_FAILURE"),1)
        self.assertIn("shock-stopped",self.events.read_text())
        self.assertIn("[停止完成·有异常]",self.log.read_text())

    def test_stale_or_foreign_report_is_not_readiness(self):
        self.env["NO_READY"]="1"
        path=self.root/"logs/continuous_depth_collection_v3/continuous_depth/report.json"
        path.parent.mkdir(parents=True)
        path.write_text(json.dumps({"schema_version":"continuous_depth_collection.v2",
            "progress_protocol":"training_sample_progress.v1","collector_pid":os.getpid(),
            "updated_at_ms":int(time.time()*1000),"runtime_status":"COLLECTING"}))
        self.start();self.assertEqual(self.proc.wait(timeout=8),1,self.log.read_text())
        self.assertNotIn("shock-started",self.events.read_text())
        self.assertIn("continuous-stopped",self.events.read_text())

    def test_cli_failure_stops_owned_collector(self):
        self.env["FAIL_SHOCK"]="1"; self.start(); self.wait_event("shock-started")
        self.assertEqual(self.proc.wait(timeout=8),9,self.log.read_text())
        self.assertIn("continuous-stopped",self.events.read_text())
        self.assertIn("[停止完成·有异常]",self.log.read_text())
        self.assertIn("退出码=9",self.log.read_text())
        self.assertNotIn("[停止未完成]",self.log.read_text())

    def test_still_running_coordinator_is_reported_as_incomplete(self):
        self.env["SLOW_STOP_SEC"]="4"
        self.env["MULTICHAIN_SHUTDOWN_TIMEOUT_SEC"]="1"
        self.start();self.wait_event("shock-started")
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=8),1,self.log.read_text())
        self.assertIn("[停止未完成]",self.log.read_text())
        self.assertNotIn("[停止完成·有异常]",self.log.read_text())
        self.assertNotIn("所有自有进程已安全退出",self.log.read_text())

    def test_busy_old_consumer_is_rejected_before_collector_replacement(self):
        target = self.root / "logs/shock_candidate_future_oos_v3"
        target.mkdir(parents=True)
        (target / "runtime.lock").write_text(str(os.getpid()))
        self.start()
        self.assertEqual(self.proc.wait(timeout=7), 75, self.log.read_text())
        self.assertEqual(self.events.read_text(), "")

    def test_two_composed_launchers_cannot_share_supervisor(self):
        self.start(); self.wait_event("shock-started")
        second = subprocess.run(["bash",str(SCRIPT)], env=self.env, capture_output=True,
                                text=True, timeout=6)
        self.assertEqual(second.returncode,75,second.stdout+second.stderr)
        self.assertEqual(self.events.read_text().count("continuous-started"),1)

    def test_interrupt_preserves_shared_gateway_without_waiting_for_it(self):
        self.env["PERSISTENT_GATEWAY"]="1"
        self.start();self.wait_event("shock-started")
        gateway=int((self.root/"gateway.pid").read_text())
        self.proc.send_signal(signal.SIGINT)
        self.assertEqual(self.proc.wait(timeout=7),130,self.log.read_text())
        os.kill(gateway,0)
        self.assertIn("continuous-stopped",self.events.read_text())


if __name__ == "__main__": unittest.main()
