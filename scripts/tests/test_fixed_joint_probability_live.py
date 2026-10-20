#!/usr/bin/env python3
"""No-network lifecycle tests of the prospective joint launcher."""
import os
import pty
import select
import signal
import subprocess
import tempfile
import time
import unittest
from functools import wraps
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LAUNCHER = ROOT / "scripts/start_fixed_joint_probability_live.sh"


def joint_restart_only(test):
    @wraps(test)
    def run(self):
        if LAUNCHER != ROOT / "scripts/start_fixed_joint_probability_live.sh":
            self.skipTest("automatic takeover is specific to the joint launcher")
        return test(self)
    return run


class FixedJointLauncherTests(unittest.TestCase):
    @joint_restart_only
    def test_no_replace_keeps_existing_collector_and_launcher_alive(self):
        with tempfile.TemporaryDirectory(prefix="joint-no-replace-") as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            first = subprocess.Popen(command, env=env, stdout=subprocess.PIPE,
                                     stderr=subprocess.PIPE, text=True)
            try:
                pid = self.wait_collector(root, first)
                result = subprocess.run(command + ["--no-replace"], env=env,
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 78, result.stdout + result.stderr)
                self.assertIn("不替换", result.stderr)
                self.assertIsNone(first.poll())
                self.assertEqual((root / "collector.pid").read_text(), pid)
                self.assertFalse((root / "collector.stopping").exists())
            finally:
                self.finish_launcher(first)

    def test_low_disk_fails_before_takeover_or_starting_any_upstream(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "continuous_ready").touch()
            result = subprocess.run(command + ["--collect-continuous-depth",
                "--collection-minimum-free-bytes", str(2**64 - 1)],
                env=env, capture_output=True, text=True, timeout=15)
            output = result.stdout + result.stderr
            self.assertEqual(result.returncode, 78, output)
            self.assertIn("CONTINUOUS_COLLECTION_LOW_DISK", output)
            self.assertIn("available_bytes=", output)
            self.assertIn("required_bytes=", output)
            self.assertFalse((root / "collector.args").exists())
            self.assertFalse((root / "status.calls").exists())
            self.assertFalse((root / "oos/launcher.lock").exists())

    def test_parallel_shutdown_propagates_failed_child_exit(self):
        with tempfile.TemporaryDirectory(prefix="shutdown-exit-") as temp:
            ready = Path(temp) / "ready"
            command = f'''
source "{ROOT / 'scripts/lib/process_tree.sh'}"
bash -c 'trap "exit 23" TERM; touch "$1"; while true; do sleep .05; done' fixture "{ready}" &
pid=$!
while [[ ! -e "{ready}" ]]; do sleep .05; done
PROCESS_STOP_REPORT_OWNER=outer PROCESS_STOP_FORCE=0 stop_process_trees_parallel 4 "$pid"
'''
            result = subprocess.run(["bash","-c",command], capture_output=True, text=True, timeout=8)
            self.assertNotEqual(result.returncode,0,result.stdout+result.stderr)
            self.assertNotIn("已安全退出",result.stdout+result.stderr)

    def test_collection_wrapper_routes_only_inherited_legacy_defaults(self):
        generation_key = "model-" + "c" * 64 + "-build-" + "d" * 64
        for case in ["v1", "v2", "v2_slash", "v3", "v3_slash", "custom", "explicit"]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as raw:
                root = Path(raw)
                command, env = self.setup_case(root, reused=True, failing=True)
                command[1] = str(ROOT / "scripts/start_continuous_depth_collection_live.sh")
                index = command.index("--output-dir")
                if case != "explicit":
                    del command[index:index+2]
                version = "v1" if case == "v1" else "v3" if case.startswith("v3") else "v2"
                legacy = root / "logs" / f"continuous_depth_collection_{version}"
                inherited = root / "my_collection" if case == "custom" else legacy
                inherited.mkdir(parents=True)
                identity = inherited / "cli_mode.json"
                old = b'{"collection_protocol":"continuous_depth_collection.v1","wall_candidate_file_sha256":null}'
                identity.write_bytes(old)
                env["FIXTURE_GENERATION_KEY"] = generation_key
                env["FIXED_JOINT_OUTPUT_DIR"] = str(inherited) + ("/" if case.endswith("_slash") else "")
                result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=15)
                self.assertEqual(result.returncode,23,result.stderr)
                args=(root/"collector.args").read_text().splitlines()
                actual=args[args.index("--output-dir")+1]
                expected = (
                    root / "oos"
                    if case == "explicit"
                    else inherited
                    if case == "custom"
                    else root / "logs/continuous_depth_collection_generations" / generation_key
                )
                self.assertEqual(Path(actual).resolve(),expected.resolve())
                self.assertEqual(identity.read_bytes(),old)
                if case in ["v1", "v2", "v2_slash", "v3", "v3_slash"]:
                    self.assertIn("旧数据保留",result.stderr)

    def test_continuous_mode_starts_while_exact_depth_warms_and_forwards_reserve(self):
        for depth_mode in ["ready", "skew", "missing", "omitted", "stale", "missing_identity", "missing_capability", "legacy_clock"]:
            with tempfile.TemporaryDirectory() as raw:
                root=Path(raw)
                command,env=self.setup_case(root,reused=True,failing=True)
                (root / f"continuous_{depth_mode}").touch()
                result=subprocess.run(command+["--collect-continuous-depth","--collection-minimum-free-bytes","123456"],
                    env=env,capture_output=True,text=True,timeout=15)
                compatible = depth_mode not in ["missing_identity", "missing_capability", "legacy_clock"]
                self.assertEqual(result.returncode,23 if compatible else 78,result.stderr)
                self.assertEqual((root/"collector.args").exists(),compatible)
                if compatible:
                    args=(root/"collector.args").read_text()
                    self.assertIn("--collect-continuous-depth",args)
                    self.assertIn("123456",args)
                self.assertFalse((root/"liquidity.pid").exists())

    def test_capable_source_with_transient_missing_local_clock_keeps_warming(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "continuous_clock_warming").touch()
            result = subprocess.run(
                command + ["--collect-continuous-depth"],
                env=env,
                capture_output=True,
                text=True,
                timeout=15,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            self.assertIn("研究输入预热超时", result.stderr)
            self.assertNotIn("continuous-local-clock-v1", result.stderr)
            self.assertFalse((root / "collector.args").exists())

    def test_continuous_depth_collection_wrapper_and_forwarding(self):
        script = ROOT / "scripts/start_continuous_depth_collection_live.sh"
        self.assertTrue(script.exists())
        body = script.read_text()
        self.assertIn("logs/continuous_depth_collection_generations", body)
        self.assertIn("--collect-continuous-depth", body)
        result = subprocess.run(["/bin/bash", str(script), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--collect-continuous-depth", result.stdout)
        launcher = LAUNCHER.read_text()
        self.assertIn("CONTINUOUS_DEPTH_COLLECTION", launcher)
        self.assertIn("continuous_protocol_compatible", launcher)

    def test_available_trade_launcher_reuses_owned_lifecycle_and_separate_ledger(self):
        script = ROOT / "scripts/start_available_trade_joint_oos_live.sh"
        self.assertTrue(script.exists())
        body = script.read_text()
        self.assertIn("available_trade_live_20261006_v1/model.json", body)
        self.assertIn("logs/available_trade_future_oos_v1", body)
        self.assertIn('exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"', body)
        result = subprocess.run(["/bin/bash", str(script), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--output-dir", result.stdout)

    @joint_restart_only
    def test_grace_timeout_does_not_force_kill_owned_writer(self):
        with tempfile.TemporaryDirectory() as raw:
            command=f'''
source "{ROOT / 'scripts/lib/process_tree.sh'}"
child() {{ trap 'sleep 3; touch "{raw}/drained"; exit 0' TERM; touch "{raw}/ready"; while true; do sleep .05; done; }}
child &
pid=$!
while [[ ! -f "{raw}/ready" ]]; do sleep .02; done
PROCESS_STOP_QUIET=1 PROCESS_STOP_FORCE=0 stop_process_trees_parallel 1 "$pid"
status=$?
if kill -0 "$pid" 2>/dev/null; then touch "{raw}/alive_after_timeout"; fi
wait "$pid"
exit "$status"
'''
            result=subprocess.run(["bash","-c",command],capture_output=True,text=True,timeout=10)
            self.assertEqual(result.returncode,1,result.stderr)
            self.assertTrue((Path(raw)/"alive_after_timeout").exists())
            self.assertTrue((Path(raw)/"drained").exists())
            self.assertNotIn("[强制]",result.stderr)

    @joint_restart_only
    def test_restart_wait_excludes_shared_gateway_descendants(self):
        import importlib.util
        spec=importlib.util.spec_from_file_location("joint_restart",ROOT/"scripts/lib/joint_oos_restart.py")
        helper=importlib.util.module_from_spec(spec)
        spec.loader.exec_module(helper)
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            gateway=root/"binance_rest_gateway"
            # Do not copy a macOS signed system executable into a temporary
            # directory: execution assessment can leave such copies stuck.
            gateway.symlink_to("/bin/sleep")
            parent=subprocess.Popen(["bash","-c",'''"$1" 60 &
printf '%s' "$!" > "$2"
trap 'exit 0' TERM
while true; do sleep .05; done
''',"fixture",str(gateway),str(root/"gateway.pid")])
            try:
                deadline=time.monotonic()+3
                while not (root/"gateway.pid").exists() and time.monotonic()<deadline: time.sleep(.02)
                gateway_pid=int((root/"gateway.pid").read_text())
                owner=helper.processes(parent.pid)[parent.pid]
                helper.stop_and_wait(owner,2,shared_binaries=(str(gateway),))
                self.assertIsNotNone(parent.poll())
                os.kill(gateway_pid,0)
            finally:
                if parent.poll() is None: parent.terminate()
                parent.wait(timeout=3)
                if (root/"gateway.pid").exists():
                    try: os.kill(int((root/"gateway.pid").read_text()),signal.SIGTERM)
                    except ProcessLookupError: pass

    def test_v3_launcher_reuses_lifecycle_with_separate_candidate_and_ledger(self):
        script = ROOT / "scripts/start_v3_wall_joint_oos_live.sh"
        self.assertTrue(script.exists())
        body = script.read_text()
        self.assertIn("v3_full_dynamic_live_20261005_v1/model.json", body)
        self.assertIn("logs/v3_full_dynamic_future_oos_v3", body)
        self.assertIn('exec bash "$ROOT_DIR/scripts/start_fixed_joint_probability_live.sh" "$@"', body)
        result = subprocess.run(["bash", str(script), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("--wall-candidate", result.stdout)

    def test_wall_repair_uses_new_default_evidence_directory(self):
        script = (ROOT / "scripts/start_active_wall_joint_oos_live.sh").read_text()
        self.assertIn("logs/active_wall_joint_future_oos_v8", script)

    def test_quiet_parallel_shutdown_redraws_one_terminal_line(self):
        master, slave = pty.openpty()
        command = f'''
source "{ROOT / 'scripts/lib/process_tree.sh'}"
child() {{ trap 'sleep 1.2; exit 0' TERM; while true; do sleep .05; done; }}
child &
pid=$!
sleep .05
PROCESS_STOP_QUIET=1 stop_process_trees_parallel 4 "$pid"
'''
        try:
            proc = subprocess.Popen(["bash", "-c", command], stdout=subprocess.PIPE, stderr=slave, text=True)
            os.close(slave)
            slave = None
            output = b""
            deadline = time.monotonic() + 8
            while time.monotonic() < deadline:
                readable, _, _ = select.select([master], [], [], .1)
                if not readable:
                    if proc.poll() is not None: break
                    continue
                try:
                    chunk = os.read(master, 4096)
                except OSError:
                    break
                if not chunk: break
                output += chunk
            proc.communicate(timeout=2)
            self.assertEqual(proc.returncode, 0, output.decode())
            self.assertIn(b"\r\x1b[2K", output)
            self.assertEqual(output.count(b"\n"), 1, "only completion ends the terminal status line")
            self.assertNotIn("再次Ctrl-C".encode(), output)
        finally:
            os.close(master)
            if slave is not None: os.close(slave)

    def test_wall_candidate_option_is_discoverable(self):
        result = subprocess.run(["bash", str(LAUNCHER), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0)
        self.assertIn("--wall-candidate", result.stdout)

    def test_verbose_option_is_discoverable(self):
        result = subprocess.run(["bash", str(LAUNCHER), "--help"], capture_output=True, text=True)
        self.assertEqual(result.returncode, 0)
        self.assertIn("--verbose", result.stdout)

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
  */v2/liquidity/snapshot)
    printf 'HTTP/1.1 200 OK\n'
    if [[ ! -f "$CASE_ROOT/continuous_missing_identity" ]]; then printf 'x-trading-source-run-id: fixture-source\n'; fi
    if [[ ! -f "$CASE_ROOT/continuous_missing_capability" && ! -f "$CASE_ROOT/continuous_legacy_clock" ]]; then printf 'x-trading-depth-capability: continuous-local-clock-v1\n'; fi
    printf '\n'
    python3 -c 'import time,json,datetime,os;root=os.environ["CASE_ROOT"];now=int(time.time()*1000);d={"schema_version":"adaptive_depth.v1","exchange_event_at_ms":now-8 if os.path.exists(root+"/continuous_skew") else now-10,"received_at_ms":now-9,"depth_update_id":5,"reference_mid_price":100,"snapshot_coverage":{"snapshot_update_id":1,"bid_floor_price":99,"ask_ceiling_price":101},"local_clock":None if os.path.exists(root+"/continuous_legacy_clock") or os.path.exists(root+"/continuous_clock_warming") else {"schema_version":"depth_local_availability_clock.v1","quality_epoch":0,"ahead_count":0,"last_ahead":None},"continuous":{"schema_version":"continuous_certified_depth.v1","max_radius_bps":100,"bids":[[99,1]],"asks":[[101,1]]}};body={"schema_version":"liquidity_api_snapshot.v2","symbol":"BTCUSDT","run_id":"engine","config_hash":"config","generated_at":datetime.datetime.fromtimestamp(now/1000,datetime.timezone.utc).isoformat(),"depth_sequence_continuous":True,"depth_age_ms":9999 if os.path.exists(root+"/continuous_stale") else 10,"adaptive_depth":None if os.path.exists(root+"/continuous_missing") else d};body.pop("adaptive_depth",None) if os.path.exists(root+"/continuous_omitted") else None;print(json.dumps(body))';;
  */v1/liquidity/snapshot)
    [[ -f "$CASE_ROOT/ready" ]] || exit 7
    if [[ -f "$CASE_ROOT/quiet" ]]; then
      python3 -c 'import time,json,datetime,os;now=int(time.time()*1000);stamp=lambda t:datetime.datetime.fromtimestamp(t/1000,datetime.timezone.utc).isoformat();e={"schema_version":"agg_trade_ingestion.v1","observed_at_ms":now,"received_sequence":42,"durable_sequence":42,"consumed_sequence":42,"runtime_queue_frames":int(os.path.exists(os.environ["CASE_ROOT"]+"/backlog")),"applied_trade_id":123,"healthy":True};print(json.dumps({"schema_version":"v1","symbol":"BTCUSDT","generated_at":stamp(now),"agg_trade_transport":{"schema_version":"agg_trade_transport.v1","observed_at_ms":now,"connected":True,"connected_at_ms":now-60000,"outage_started_ms":None,"ingestion":e},"snapshot":{"recent_agg_trades":[{"ts":stamp(now-10000),"price":100,"aggregate_trade_id":123}]}}))'
      exit 0
    fi
    python3 -c 'import time,json,datetime,os;now=int(time.time()*1000);legacy=os.path.exists(os.environ["CASE_ROOT"]+"/legacy");body={"schema_version":"v1","symbol":"BTCUSDT","generated_at":datetime.datetime.fromtimestamp(now/1000,datetime.timezone.utc).isoformat(),"snapshot":{"is_execution_grade":False,"recent_agg_trades":[{"ts":datetime.datetime.fromtimestamp(now/1000,datetime.timezone.utc).isoformat(),"price":100,"aggregate_trade_id":123}]}};body.update({} if legacy else {"agg_trade_transport":{"schema_version":"agg_trade_transport.v1","observed_at_ms":now,"connected":True,"connected_at_ms":now-10000,"outage_started_ms":None}});print(json.dumps(body))';;
  *) exit 7;;
esac
""",
            "liquidity": """#!/usr/bin/env bash
printf '%s' "$$" > "$CASE_ROOT/liquidity.pid"
touch "$CASE_ROOT/ready"
printf 'HIDDEN UPSTREAM NOISE\n'
trap 'touch "$CASE_ROOT/liquidity.stopping"; sleep "${LIQUIDITY_DRAIN_SECONDS:-0}"; rm -f "$CASE_ROOT/ready"; touch "$CASE_ROOT/liquidity.drained"; exit 0' TERM INT
while true; do sleep 1; done
""",
            "collector": """#!/usr/bin/env bash
for arg in "$@"; do
  if [[ "$arg" == --print-collection-generation-key ]]; then
    printf '%s\n' "$FIXTURE_GENERATION_KEY"
    exit 0
  fi
done
for arg in "$@"; do [[ "$arg" != --validate-only ]] || exit 0; done
output=""
previous=""
for arg in "$@"; do
  if [[ "$previous" == --output-dir ]]; then output="$arg"; break; fi
  previous="$arg"
done
mkdir -p "$output"
if [[ -f "$output/runtime.lock" ]]; then
  owner="$(cat "$output/runtime.lock")"
  if kill -0 "$owner" 2>/dev/null; then printf 'recorder already running\\n' >&2; exit 73; fi
  rm "$output/runtime.lock"
fi
(set -o noclobber; printf '%s\\n' "$$" > "$output/runtime.lock") || exit 73
touch "$CASE_ROOT/started.$$"
printf '%s\n' "$@" > "$CASE_ROOT/collector.args"
printf '%s' "$$" > "$CASE_ROOT/collector.pid"
trap 'touch "$CASE_ROOT/collector.stopping"; sleep "${DRAIN_SECONDS:-0}"; rm "$output/runtime.lock"; touch "$CASE_ROOT/drained" "$CASE_ROOT/drained.$$"; exit 0' TERM INT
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

    def wait_collector(self, root, proc, previous=None, timeout=10):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            path = root / "collector.pid"
            if path.exists() and path.read_text() not in ("", previous):
                return path.read_text()
            if proc.poll() is not None:
                stdout,stderr=proc.communicate(timeout=2)
                self.fail(f"new collector did not start (exit={proc.returncode}): {stdout} {stderr}")
            time.sleep(.05)
        self.fail(f"new collector did not start (exit={proc.poll()})")

    def finish_launcher(self, proc):
        if proc.poll() is None:
            proc.terminate()
        return proc.communicate(timeout=20)

    @joint_restart_only
    def test_restart_waits_for_owned_drain_and_preserves_ledger(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            env.update(DRAIN_SECONDS="2", LIQUIDITY_DRAIN_SECONDS="3")
            first = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            second = None
            try:
                old_pid = self.wait_collector(root, first)
                old_source = (root / "liquidity.pid").read_text()
                ledger = root / "oos/predictions.jsonl"
                ledger.write_text('{"existing_prediction":1}\n')
                second = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                new_pid = self.wait_collector(root, second, previous=old_pid)
                self.assertIsNotNone(first.poll(), "old coordinator must exit before replacement")
                self.assertTrue((root / f"drained.{old_pid}").exists())
                self.assertTrue((root / "liquidity.drained").exists())
                self.assertNotEqual((root / "liquidity.pid").read_text(), old_source)
                self.assertEqual(subprocess.run(["ps", "-p", old_source, "-o", "stat="], capture_output=True, text=True).stdout.strip(), "")
                self.assertEqual((root / "oos/runtime.lock").read_text().strip(), new_pid)
                self.assertEqual(ledger.read_text(), '{"existing_prediction":1}\n')
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_restart_migrates_legacy_coordinator_without_launcher_lease(self):
        import sys
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            # Emulate only the absent pre-change lease, keeping the real Bash
            # coordinator, child ownership and recorder lock unchanged.
            shim = root / "bin/python3"
            shim.write_text(f'''#!/usr/bin/env bash
if [[ "${{LEGACY_FIXTURE:-0}}" == 1 && "$1" == */joint_oos_restart.py ]]; then exit 0; fi
exec "{sys.executable}" "$@"
''')
            shim.chmod(0o755)
            first = subprocess.Popen(command, env={**env, "LEGACY_FIXTURE":"1"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            second = None
            try:
                old_pid = self.wait_collector(root, first)
                second = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                self.wait_collector(root, second, previous=old_pid)
                self.assertIsNotNone(first.poll())
                self.assertTrue((root / f"drained.{old_pid}").exists())
                self.assertTrue((root / "liquidity.drained").exists())
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_legacy_restart_drains_recorder_before_coordinator_force_deadline(self):
        import sys
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            command,env=self.setup_case(root,reused=True)
            (root/"scripts").mkdir()
            (root/"scripts/lib").symlink_to(ROOT/"scripts/lib",target_is_directory=True)
            launcher=root/"scripts/start_fixed_joint_probability_live.sh"
            # A shortened old force deadline exposes the legacy path without a
            # 45-second test. Only the fixture's shutdown policy is changed.
            body=LAUNCHER.read_text().replace("stop_process_trees_parallel 45", "stop_process_trees_parallel 1")
            body=body.replace("PROCESS_STOP_FORCE=0", "PROCESS_STOP_FORCE=1")
            launcher.write_text(body)
            command[1]=str(launcher.resolve())
            shim=root/"bin/python3"
            shim.write_text(f'''#!/usr/bin/env bash
if [[ "${{LEGACY_FIXTURE:-0}}" == 1 && "$1" == */joint_oos_restart.py ]]; then exit 0; fi
exec "{sys.executable}" "$@"
''')
            shim.chmod(0o755)
            first=subprocess.Popen(command,env={**env,"LEGACY_FIXTURE":"1","DRAIN_SECONDS":"3"},stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            second=None
            try:
                old_pid=self.wait_collector(root,first)
                second=subprocess.Popen(command,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
                self.wait_collector(root,second,previous=old_pid)
                self.assertTrue((root/f"drained.{old_pid}").exists(),"old recorder must save before coordinator cleanup")
            finally:
                if second is not None:self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_relative_common_launcher_remains_supported(self):
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            command,env=self.setup_case(root,reused=True,failing=True)
            command[1]="scripts/start_fixed_joint_probability_live.sh"
            result=subprocess.run(command,cwd=ROOT,env=env,capture_output=True,text=True,timeout=10)
            self.assertEqual(result.returncode,23,result.stderr)
            self.assertTrue((root/"collector.pid").exists())

    @joint_restart_only
    def test_restart_timeout_never_starts_another_recorder(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            first = subprocess.Popen(command, env={**env, "DRAIN_SECONDS":"4"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                old_pid = self.wait_collector(root, first)
                result = subprocess.run(command+["--restart-timeout-sec", "1"], env=env, capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, 78, result.stderr)
                self.assertIn("退出超时", result.stderr)
                self.assertIsNone(first.poll(), "must not force kill old draining coordinator")
                self.assertEqual((root / "collector.pid").read_text(), old_pid)
                self.assertEqual((root / "oos/runtime.lock").read_text().strip(), old_pid)
            finally:
                first.communicate(timeout=12)
            self.assertTrue((root / f"drained.{old_pid}").exists())

    @joint_restart_only
    def test_ctrl_c_cancels_restart_wait_without_starting_a_recorder(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            first = subprocess.Popen(command, env={**env, "DRAIN_SECONDS":"4"}, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            second = None
            try:
                old_pid = self.wait_collector(root, first)
                second = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                deadline=time.monotonic()+5
                while not (root / "collector.stopping").exists() and time.monotonic()<deadline: time.sleep(.05)
                self.assertTrue((root / "collector.stopping").exists())
                second.send_signal(signal.SIGINT)
                _, stderr=second.communicate(timeout=2)
                self.assertEqual(second.returncode,130,stderr)
                self.assertEqual((root / "collector.pid").read_text(),old_pid)
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_simultaneous_restarts_have_only_one_takeover_winner(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            first=subprocess.Popen(command,env={**env,"DRAIN_SECONDS":"3"},stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            second=None
            try:
                old_pid=self.wait_collector(root,first)
                second=subprocess.Popen(command,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
                deadline=time.monotonic()+5
                while not (root/"collector.stopping").exists() and time.monotonic()<deadline: time.sleep(.05)
                self.assertTrue((root/"collector.stopping").exists())
                third=subprocess.run(command,env=env,capture_output=True,text=True,timeout=5)
                self.assertEqual(third.returncode,78,third.stderr)
                self.assertIn("重启正在进行",third.stderr)
                self.wait_collector(root,second,previous=old_pid)
                self.assertEqual(len(list(root.glob("started.*"))),2)
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_restart_different_output_does_not_stop_existing_session(self):
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            command,env=self.setup_case(root,reused=True)
            first=subprocess.Popen(command,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
            second=None
            try:
                old_pid=self.wait_collector(root,first)
                second=subprocess.Popen(command+["--output-dir",str(root/"other-oos")],env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
                self.wait_collector(root,second,previous=old_pid)
                self.assertIsNone(first.poll())
                self.assertFalse((root/f"drained.{old_pid}").exists())
                self.assertEqual((root/"oos/runtime.lock").read_text().strip(),old_pid)
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    @joint_restart_only
    def test_restart_rejects_foreign_live_recorder_pid_without_network(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "oos").mkdir()
            lock = root / "oos/runtime.lock"
            lock.write_text(f"{os.getpid()}\n")
            result = subprocess.run(command, env=env, capture_output=True, text=True, timeout=10)
            self.assertEqual(result.returncode, 78, result.stderr)
            self.assertIn("拒绝", result.stderr)
            self.assertFalse((root / "status.calls").exists(), "must stop before gateway access")
            self.assertEqual(lock.read_text(), f"{os.getpid()}\n")

    @joint_restart_only
    def test_restart_replaces_coordinator_during_cooldown(self):
        import json
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True, failing=True)
            (root / "cooldown.json").write_text(json.dumps({"cooldown_until_ms":int(time.time()*1000)+60000,"cooldown_reason":"http_418"}))
            first = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            second = None
            try:
                deadline = time.monotonic()+5
                while not (root / "status.calls").exists() and time.monotonic()<deadline: time.sleep(.05)
                self.assertFalse((root / "collector.pid").exists())
                second = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
                deadline = time.monotonic()+5
                while first.poll() is None and time.monotonic()<deadline: time.sleep(.05)
                self.assertEqual(first.poll(), 130, "cooldown owner must also be replaced")
                self.assertIsNone(second.poll())
                self.assertFalse((root / "collector.pid").exists())
            finally:
                if second is not None: self.finish_launcher(second)
                self.finish_launcher(first)

    def assert_not_running(self, path):
        if not path.exists():
            return
        status = subprocess.run(["ps", "-p", path.read_text(), "-o", "stat="],
                                capture_output=True, text=True).stdout.strip()
        self.assertTrue(not status or status.startswith("Z"), status)

    def test_collector_is_direct_child_and_ctrl_c_allows_drain(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            env["DRAIN_SECONDS"] = "7"
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                deadline = time.monotonic() + 8
                while not (root / "collector.pid").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                self.assertTrue((root / "collector.pid").exists())
                parent = subprocess.check_output(["ps", "-p", (root / "collector.pid").read_text(), "-o", "ppid="], text=True)
                self.assertEqual(int(parent.strip()), proc.pid)
                proc.send_signal(signal.SIGINT)
                stdout, stderr = proc.communicate(timeout=20)
                self.assertEqual(proc.returncode, 130, stderr)
                self.assertTrue((root / "drained").exists(), "collector must finish durable shutdown")
                self.assert_not_running(root / "collector.pid")
                self.assert_not_running(root / "liquidity.pid")
                self.assertNotIn("[强制]", stdout + stderr)
            finally:
                if proc.poll() is None: proc.terminate()
                proc.communicate(timeout=20)

    def test_owned_shutdown_is_parallel_and_quiet(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            env.update(DRAIN_SECONDS="3", LIQUIDITY_DRAIN_SECONDS="3")
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
            try:
                deadline = time.monotonic() + 8
                while not (root / "collector.pid").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                self.assertTrue((root / "collector.pid").exists())
                started = time.monotonic()
                proc.send_signal(signal.SIGINT)
                deadline = started + 3
                while not (root / "liquidity.stopping").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                stopped_together = (root / "liquidity.stopping").exists() and not (root / "drained").exists()
                stdout, stderr = proc.communicate(timeout=15)
                elapsed = time.monotonic() - started
                print(f"parallel shutdown: two 3s drains completed in {elapsed:.3f}s")
                self.assertTrue(stopped_together, "source must receive TERM before consumer finishes draining")
                self.assertLess(elapsed, 6, f"drains should overlap, took {elapsed:.2f}s")
                self.assertEqual(proc.returncode, 130, stderr)
                self.assertTrue((root / "drained").exists())
                self.assertTrue((root / "liquidity.drained").exists())
                self.assertIn("[停止]", stderr)
                self.assertNotIn("排空中", stderr, "non-TTY must not print periodic shutdown lines")
                self.assertNotIn("再次Ctrl-C立即强制", stderr)
                self.assert_not_running(root / "collector.pid")
                self.assert_not_running(root / "liquidity.pid")
            finally:
                if proc.poll() is None: proc.terminate()
                proc.communicate(timeout=20)

    def test_terminal_group_interrupt_drains_without_second_signal_force(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root)
            env["DRAIN_SECONDS"] = "2"
            proc = subprocess.Popen(command, env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                    text=True, start_new_session=True)
            try:
                deadline = time.monotonic() + 8
                while not (root / "collector.pid").exists() and time.monotonic() < deadline:
                    time.sleep(.05)
                self.assertTrue((root / "collector.pid").exists())
                os.killpg(proc.pid, signal.SIGINT)
                time.sleep(.2)
                if proc.poll() is None: proc.send_signal(signal.SIGINT)
                stdout, stderr = proc.communicate(timeout=15)
                self.assertEqual(proc.returncode, 130, stderr)
                self.assertTrue((root / "drained").exists())
                self.assert_not_running(root / "collector.pid")
                self.assert_not_running(root / "liquidity.pid")
                self.assertNotIn("[强制]", stdout + stderr)
            finally:
                if proc.poll() is None: proc.terminate()
                proc.communicate(timeout=20)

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
            command += ["--wall-candidate", str(root / "wall-model.json"), "--verbose"]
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
                self.assertIn("--verbose", args)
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

    def test_quiet_source_requires_drained_evidence(self):
        for backlog in [False, True]:
            with tempfile.TemporaryDirectory() as raw:
                root=Path(raw)
                command,env=self.setup_case(root,reused=True,failing=True)
                (root/"quiet").touch()
                if backlog: (root/"backlog").touch()
                result=subprocess.run(command,env=env,capture_output=True,text=True,timeout=15)
                self.assertEqual(result.returncode,1 if backlog else 23,result.stderr)
                self.assertEqual((root/"collector.pid").exists(),not backlog)

    def test_transient_runtime_source_outage_freezes_without_stopping_collector(self):
        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            command, env = self.setup_case(root, reused=True)
            scripts = root / "scripts"
            scripts.mkdir()
            (scripts / "lib").symlink_to(ROOT / "scripts/lib", target_is_directory=True)
            launcher = scripts / "start_fixed_joint_probability_live.sh"
            body = LAUNCHER.read_text()
            self.assertEqual(body.count("interruptible_sleep 5"), 1)
            launcher.write_text(body.replace("interruptible_sleep 5", "sleep 0.05"))
            command[1] = str(launcher)
            proc = subprocess.Popen(
                command,
                env=env,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            )
            output = ""
            try:
                collector_pid = self.wait_collector(root, proc)
                (root / "ready").unlink()
                time.sleep(0.8)
                self.assertIsNone(
                    proc.poll(),
                    "a recoverable live-source outage must not terminate the coordinator",
                )
                os.kill(int(collector_pid), 0)
                (root / "ready").touch()
                time.sleep(0.2)
                self.assertIsNone(proc.poll(), "the same collector must survive recovery")
            finally:
                (root / "ready").touch()
                stdout, stderr = self.finish_launcher(proc)
                output = stdout + stderr
            self.assertIn("[暂停] 研究输入暂时不合格", output)
            self.assertIn("[恢复] 研究输入重新合格", output)
            self.assertNotIn("[失败] 上游持续不合格", output)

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
