"""No-network operator workflow tests; only temporary workers receive signals."""
import fcntl
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time
import unittest
from unittest import mock
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[2]
ENTRY = ROOT / "scripts/start_continuous_state_oos_live.sh"
sys.path.insert(0, str(ROOT / "scripts/lib"))
import joint_oos_restart
import continuous_state_launcher


class NoReplacement(unittest.TestCase):
    def test_oos_generation_is_stable_and_changes_with_frozen_binary(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            model = root / "model"
            model.mkdir()
            for name in ["bases", "joint", "model", "prior_model", "producer_model"]:
                (model / (name + ".json")).write_text("{}")
            binary = root / "oos"
            binary.write_bytes(b"first")
            common = dict(
                output_dir=None,
                output_generation_root=root / "outputs",
                collection=root / "collection",
                model_dir=model,
                oos_binary=binary,
            )
            first = SimpleNamespace(**common)
            first_key = continuous_state_launcher.resolve_output(first, "generation-a")
            repeated = SimpleNamespace(**common)
            repeated_key = continuous_state_launcher.resolve_output(repeated, "generation-a")
            self.assertEqual(first_key, repeated_key)
            self.assertEqual(first.output_dir, repeated.output_dir)

            binary.write_bytes(b"second")
            changed = SimpleNamespace(**common)
            changed_key = continuous_state_launcher.resolve_output(changed, "generation-a")
            self.assertNotEqual(changed_key, first_key)
            self.assertNotEqual(changed.output_dir, first.output_dir)

    def test_launcher_lease_requires_matching_live_process_identity(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            source = root / "continuous_depth"
            launcher = ROOT / "scripts/start_fixed_joint_probability_live.sh"
            row = {"pid":os.getpid(),"started":"this start","command":f"bash {launcher} --output-dir {root}"}
            args = SimpleNamespace(collection=source, collection_launcher=ROOT/"scripts/start_continuous_depth_collection_live.sh")
            payload = {"schema_version":"joint_oos_launcher.v1","output_dir":str(root),
                       "launcher":str(launcher),"owner":row}
            path = root/"launcher.lock"
            path.write_text(json.dumps(payload))
            with mock.patch.object(continuous_state_launcher,"processes",return_value={row["pid"]:row}):
                self.assertEqual(continuous_state_launcher.launcher_owner(args),row)
            for current in [None,dict(row,started="reused pid"),dict(row,command="other command")]:
                with mock.patch.object(continuous_state_launcher,"processes",return_value={} if current is None else {row["pid"]:current}):
                    self.assertIsNone(continuous_state_launcher.launcher_owner(args))
            for malformed in [None, 123, [], {}]:
                with self.subTest(command=malformed):
                    path.write_text(json.dumps(dict(payload, owner=dict(row, command=malformed))))
                    self.assertIsNone(continuous_state_launcher.launcher_owner(args))
            payload["output_dir"] = str(root/"other")
            path.write_text(json.dumps(payload))
            with mock.patch.object(continuous_state_launcher,"processes",return_value={row["pid"]:row}):
                self.assertIsNone(continuous_state_launcher.launcher_owner(args))
            path.write_text('{"unfinished":')
            self.assertIsNone(continuous_state_launcher.launcher_owner(args))

    def test_shared_gateway_no_replace_never_calls_replacement(self):
        script = f'''
source "{ROOT / 'scripts/lib/binance_rest_gateway.sh'}"
binance_rest_gateway_validate_local_url() {{ return 0; }}
binance_rest_gateway_health() {{ return 78; }}
binance_rest_gateway_replace_incompatible_local() {{ echo REPLACEMENT_CALLED; return 79; }}
BINANCE_REST_GATEWAY_NO_REPLACE=1 binance_rest_gateway_ensure /unused 1
'''
        result = subprocess.run(['/bin/bash','-c',script],capture_output=True,text=True)
        self.assertEqual(result.returncode,78,result.stdout+result.stderr)
        self.assertNotIn('REPLACEMENT_CALLED',result.stdout)

    def test_no_replace_refuses_existing_legacy_owner_without_signalling(self):
        with tempfile.TemporaryDirectory() as temp:
            output = Path(temp).resolve()
            launcher = str(output / 'launcher.sh')
            owner = {'pid':os.getpid(), 'command':f'bash {launcher}'}
            with (output / 'launcher.lock').open('a+') as lease:
                args=SimpleNamespace(output_dir=str(output),launcher=launcher,
                    owner_pid=os.getpid(),fd=lease.fileno(),collector='/collector',gateway='/gateway',
                    timeout_sec=1,no_replace=True)
                with mock.patch.object(joint_oos_restart,'processes',return_value={os.getpid():owner}), \
                     mock.patch.object(joint_oos_restart,'legacy_owner',return_value=({'pid':1234},None)), \
                     mock.patch.object(joint_oos_restart,'stop_and_wait') as stop:
                    with self.assertRaisesRegex(joint_oos_restart.RestartError,'不替换'):
                        joint_oos_restart.claim(args)
                    stop.assert_not_called()

WORKER = r'''
import json, os, signal, sys, time
from pathlib import Path
root=Path(os.environ['CASE_ROOT']); role=sys.argv[1]; pid=int(sys.argv[2]); stop=False
def event(name):
    with (root/'events').open('a') as f: f.write(name+'\n')
def stopping(*_):
    global stop
    stop=True
signal.signal(signal.SIGTERM,stopping); signal.signal(signal.SIGINT,stopping)
(root/(role+'.pid')).write_text(str(pid))
args=sys.argv[3:]; (root/(role+'.args')).write_text(json.dumps(args)); event(role+'_started')
def option(name, default):
    return Path(args[args.index(name)+1]).resolve() if name in args else default
if role == 'source':
    source=option('--output-dir',root/'collection')/'continuous_depth'
elif role == 'oos':
    source=option('--collection',root/'collection'/'continuous_depth')
else:
    source=root/'collection'/'continuous_depth'
source.mkdir(parents=True,exist_ok=True)
(source/'canonical_evidence_inbox').mkdir(parents=True,exist_ok=True)
if role=='source' and os.environ.get('SOURCE_FAIL')=='1':
    print('Error: TEST_SOURCE_FAILURE',flush=True); sys.exit(23)
if role=='source' and os.environ.get('SOURCE_COOLDOWN')=='1':
    print('[冷却] cooldown_until_ms='+str(int(time.time()*1000)+3000),flush=True)
if role=='oos':
    r=json.loads((source/'report.json').read_text())
    assert r['runtime_status']=='COLLECTING'
    assert int(time.time()*1000)-r['stats']['last_receipt_ms']<=30000
    if os.environ.get('OOS_FAIL')=='1': sys.exit(27)
while not stop:
    if role=='source':
        now=int(time.time()*1000); ready=(root/'allow_ready').exists()
        r={'schema_version':'continuous_depth_collection.v2','actionable':False,
           'runtime_status':'COLLECTING' if ready else 'WARMING_UP',
           'collector_pid':pid,'updated_at_ms':now,
           'stats':{'last_receipt_ms':now if ready and not (root/'stale_receipt').exists() else now-90000}}
        tmp=source/'report.tmp'; tmp.write_text(json.dumps(r)); tmp.replace(source/'report.json')
    time.sleep(.03)
event(role+'_stopped')
sys.exit(int(os.environ.get('STOP_EXIT','0')) if role=='source' else 0)
'''


class OperatorLauncher(unittest.TestCase):
    def setUp(self):
        self.assertTrue(ENTRY.exists(), "missing one-command OOS operator launcher")
        self.temp = tempfile.TemporaryDirectory(prefix="state-operator-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.generation_key = "model-" + "a" * 64 + "-build-" + "b" * 64
        self.env = dict(os.environ, CASE_ROOT=str(self.root), TRADING_RUNTIME_ROOT=str(self.root),
                        TEST_GENERATION_KEY=self.generation_key)
        self.procs = []
        self.addCleanup(self.stop_workers)
        (self.root / "worker.py").write_text(WORKER)
        for role in ["source", "evidence", "oos"]:
            script = self.root / (role + ".sh")
            generation_probe = '''
for arg in "$@"; do
  if [[ "$arg" == "--print-collection-generation-key" ]]; then
    printf '%s\\n' "$TEST_GENERATION_KEY"
    exit 0
  fi
done
''' if role == "source" else ""
            script.write_text('''#!/bin/bash
''' + generation_probe + '''
child=""
trap 'if [[ -n "$child" ]]; then kill -TERM "$child" 2>/dev/null || true; wait "$child"; exit $?; fi' TERM INT
python3 "$CASE_ROOT/worker.py" ''' + role + ''' "$$" "$@" &
child=$!
wait "$child"
exit $?
''')
            script.chmod(0o755)
        model = self.root / "model"
        model.mkdir()
        for name in ["model", "producer_model", "prior_model", "bases", "joint"]:
            (model / (name + ".json")).write_text('{}')
        self.command = ["/bin/bash", str(ENTRY), "--model-dir", str(model),
                        "--collection", str(self.root / "collection/continuous_depth"),
                        "--output-dir", str(self.root / "oos"),
                        "--oos-binary", str(self.root / "oos.sh"),
                        "--evidence-sidecar-binary", str(self.root / "evidence.sh"),
                        "--evidence-inbox", str(self.root / "collection/continuous_depth/canonical_evidence_inbox"),
                        "--evidence-output", str(self.root / "evidence-sidecar"),
                        "--collector-binary", str(self.root / "source.sh"),
                        "--collection-launcher", str(self.root / "source.sh"),
                        "--startup-timeout-sec", "4", "--shutdown-timeout-sec", "4"]

    def stop_workers(self):
        for p, stream in reversed(self.procs):
            if p.poll() is None:
                p.send_signal(signal.SIGTERM)
                p.wait(timeout=8)
            stream.close()

    def launch(self, command=None, env=None):
        out = (self.root / f"output-{len(self.procs)}").open("w+")
        p = subprocess.Popen(command or self.command, env=env or self.env, stdout=out,
                             stderr=out, start_new_session=True)
        self.procs.append((p, out))
        return p

    def events(self):
        p = self.root / "events"
        return p.read_text().splitlines() if p.exists() else []

    def wait_event(self, event):
        deadline = time.monotonic() + 6
        while event not in self.events() and time.monotonic() < deadline:
            time.sleep(.05)
        self.assertIn(event, self.events(), '\n'.join(p.read_text() for p in self.root.glob('output-*')))

    def external_source(self):
        p = self.launch(["/bin/bash", str(self.root / "source.sh"), "--collect-continuous-depth",
                         "--output-dir", str(self.root / "collection")])
        self.wait_event("source_started")
        time.sleep(.1)
        return p

    def test_cold_start_waits_then_starts_only_selected_oos_and_ctrl_c_drains(self):
        source = self.root / "collection/continuous_depth"
        source.mkdir(parents=True)
        (source / "report.json").write_text(json.dumps({'runtime_status':'STOPPED','updated_at_ms':1}))
        p = self.launch()
        self.wait_event("source_started")
        self.assertNotIn("oos_started", self.events())
        (self.root / "allow_ready").touch()
        self.wait_event("oos_started")
        args = json.loads((self.root / "source.args").read_text())
        self.assertIn("--no-replace", args)
        self.assertEqual(args[args.index("--artifact") + 1], str(self.root / "model/producer_model.json"))
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 130)
        self.assertLess(self.events().index("oos_stopped"), self.events().index("source_stopped"))

    def test_reuses_external_source_without_stopping_it(self):
        (self.root / "allow_ready").touch()
        external = self.external_source()
        p = self.launch()
        self.wait_event("oos_started")
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 130)
        self.assertIsNone(external.poll())
        self.assertEqual(self.events().count("source_started"), 1)
        self.assertNotIn("source_stopped", self.events())

    def test_evidence_sidecar_reuses_collector_inbox_and_never_starts_another_market_source(self):
        (self.root / "allow_ready").touch()
        p = self.launch()
        self.wait_event("evidence_started")
        self.wait_event("oos_started")
        evidence_args = json.loads((self.root / "evidence.args").read_text())
        self.assertEqual(
            evidence_args[evidence_args.index("--input-dir") + 1],
            str(self.root / "collection/continuous_depth/canonical_evidence_inbox"),
        )
        self.assertEqual(
            evidence_args[evidence_args.index("--output-dir") + 1],
            str(self.root / "evidence-sidecar"),
        )
        oos_args = json.loads((self.root / "oos.args").read_text())
        self.assertEqual(
            oos_args[oos_args.index("--evidence-dir") + 1],
            str(self.root / "evidence-sidecar"),
        )
        self.assertEqual(self.events().count("source_started"), 1)
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 130)
        events = self.events()
        self.assertLess(events.index("oos_stopped"), events.index("evidence_stopped"))
        self.assertLess(events.index("evidence_stopped"), events.index("source_stopped"))

    def test_default_collection_binds_current_generation(self):
        command = self.command[:]
        for option in ["--collection", "--evidence-inbox", "--evidence-output", "--output-dir"]:
            index = command.index(option)
            del command[index:index + 2]
        (self.root / "allow_ready").touch()
        process = self.launch(command)
        self.wait_event("oos_started")

        generation = self.root / "logs/continuous_depth_collection_generations" / self.generation_key
        collection = generation / "continuous_depth"
        source_args = json.loads((self.root / "source.args").read_text())
        evidence_args = json.loads((self.root / "evidence.args").read_text())
        oos_args = json.loads((self.root / "oos.args").read_text())
        self.assertEqual(source_args[source_args.index("--output-dir") + 1], str(generation))
        self.assertEqual(
            evidence_args[evidence_args.index("--input-dir") + 1],
            str(collection / "canonical_evidence_inbox"),
        )
        self.assertEqual(oos_args[oos_args.index("--collection") + 1], str(collection))
        output = Path(oos_args[oos_args.index("--output-dir") + 1])
        self.assertEqual(
            output.parent,
            self.root / "logs/continuous_state_future_oos_generations",
        )
        self.assertRegex(output.name, r"\Astate-[0-9a-f]{64}\Z")
        self.assertNotEqual(output, self.root / "logs/continuous_state_future_oos_v3")
        self.assertEqual(
            Path(evidence_args[evidence_args.index("--output-dir") + 1]),
            output / "canonical_evidence_sidecar",
        )

        process.send_signal(signal.SIGINT)
        self.assertEqual(process.wait(timeout=8), 130)

    def test_invalid_default_generation_key_fails_before_child_start(self):
        command = self.command[:]
        for option in ["--collection", "--evidence-inbox"]:
            index = command.index(option)
            del command[index:index + 2]
        process = self.launch(command, dict(self.env, TEST_GENERATION_KEY="../invalid"))
        deadline = time.monotonic() + 2
        while process.poll() is None and time.monotonic() < deadline:
            time.sleep(.02)
        self.assertIsNotNone(process.poll(), "invalid identity must fail before warm-up")
        self.assertNotEqual(process.returncode, 0)
        self.assertEqual(self.events(), [])
        self.assertIn("无效采集代际身份", (self.root / "output-0").read_text())

    def test_default_uses_filtered_binary_and_new_ledger_without_stopping_collection(self):
        binary = self.root / 'target/release/continuous_state_filtered_oos'
        binary.parent.mkdir(parents=True)
        binary.write_bytes((self.root / 'oos.sh').read_bytes()); binary.chmod(0o755)
        command = self.command[:]
        for option in ['--oos-binary', '--output-dir']:
            i = command.index(option); del command[i:i+2]
        (self.root / 'allow_ready').touch()
        p = self.launch(command)
        self.wait_event('oos_started')
        args = json.loads((self.root / 'oos.args').read_text())
        output = Path(args[args.index('--output-dir')+1])
        self.assertEqual(output.parent, self.root / 'logs/continuous_state_future_oos_generations')
        self.assertRegex(output.name, r'\Astate-[0-9a-f]{64}\Z')
        report = self.root / 'collection/continuous_depth/report.json'
        before = json.loads(report.read_text())['updated_at_ms']
        time.sleep(.15)
        self.assertGreater(json.loads(report.read_text())['updated_at_ms'], before)
        self.assertNotIn('source_stopped',self.events())
        p.send_signal(signal.SIGINT); self.assertEqual(p.wait(timeout=8),130)

    def test_fresh_report_stale_receipt_does_not_launch_oos(self):
        (self.root / "allow_ready").touch(); (self.root / "stale_receipt").touch()
        external = self.external_source()
        p = self.launch()
        self.assertNotEqual(p.wait(timeout=8), 0)
        self.assertNotIn("oos_started", self.events())
        self.assertIsNone(external.poll())

    def test_startup_source_failure_surfaces_reason(self):
        p = self.launch(env=dict(self.env, SOURCE_FAIL="1"))
        self.assertNotEqual(p.wait(timeout=8), 0)
        self.assertNotIn("oos_started", self.events())
        self.assertIn("TEST_SOURCE_FAILURE", (self.root / "output-0").read_text())

    def test_oos_failure_stops_owned_source(self):
        (self.root / "allow_ready").touch()
        p = self.launch(env=dict(self.env, OOS_FAIL="1"))
        self.assertEqual(p.wait(timeout=8), 27)
        self.assertIn("source_stopped", self.events())

    def test_ctrl_c_during_warmup_stops_owned_source(self):
        p = self.launch(); self.wait_event("source_started")
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 130)
        self.assertIn("source_stopped", self.events())
        self.assertNotIn("oos_started", self.events())

    def test_duplicate_operator_does_not_restart_anything(self):
        (self.root / "allow_ready").touch()
        first = self.launch(); self.wait_event("oos_started")
        other = self.launch()
        self.assertNotEqual(other.wait(timeout=5), 0)
        self.assertEqual(self.events().count("source_started"), 1)
        self.assertEqual(self.events().count("oos_started"), 1)
        self.assertIsNone(first.poll())

    def test_active_raw_oos_lock_prevents_upstream_start(self):
        output = self.root / "oos"; output.mkdir()
        with (output / "runtime.lock").open('a+') as f:
            fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
            p = self.launch()
            self.assertNotEqual(p.wait(timeout=5), 0)
        self.assertEqual(self.events(), [])

    def test_failed_drain_is_not_reported_as_success(self):
        (self.root / "allow_ready").touch()
        p = self.launch(env=dict(self.env, STOP_EXIT="23")); self.wait_event("oos_started")
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 1)
        self.assertNotIn("所有自有进程已安全退出", (self.root / "output-0").read_text())

    def test_warmup_failed_drain_overrides_interrupt_status(self):
        p = self.launch(env=dict(self.env, STOP_EXIT="23")); self.wait_event("source_started")
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8), 1)
        self.assertNotIn("oos_started", self.events())

    def test_source_exit_during_oos_stops_consumer(self):
        (self.root / "allow_ready").touch()
        external = self.external_source()
        p = self.launch(); self.wait_event("oos_started")
        external.send_signal(signal.SIGTERM); external.wait(timeout=5)
        self.assertNotEqual(p.wait(timeout=8), 0)
        self.assertIn("oos_stopped", self.events())

    def test_stale_external_warmup_is_waited_not_replaced(self):
        external = self.external_source()
        p = self.launch()
        time.sleep(.5)
        self.assertEqual(self.events().count('source_started'), 1)
        self.assertNotIn('oos_started', self.events())
        (self.root / 'allow_ready').touch(); self.wait_event('oos_started')
        p.send_signal(signal.SIGINT); p.wait(timeout=8)
        self.assertIsNone(external.poll())

    def test_orphaned_busy_lock_is_not_mistaken_for_a_warming_collector(self):
        source = self.root / "collection/continuous_depth"
        source.mkdir(parents=True)
        dead = subprocess.Popen(["/usr/bin/true"]); dead.wait(timeout=3)
        report = source / "report.json"
        report.write_text(json.dumps({"runtime_status":"STOPPED","collector_pid":dead.pid}))
        lease_path = source.parent / "launcher.lock"
        with lease_path.open("a+") as lease:
            lease.write(json.dumps({"schema_version":"joint_oos_launcher.v1",
                "output_dir":str(source.parent),"launcher":str(self.root/"source.sh"),
                "owner":{"pid":dead.pid,"command":f"bash {self.root/'source.sh'}","started":"old"}}))
            lease.flush()
            before = lease_path.read_bytes()
            fcntl.flock(lease,fcntl.LOCK_EX|fcntl.LOCK_NB)
            p = self.launch()
            self.assertEqual(p.wait(timeout=8), 1)
            output = (self.root/"output-0").read_text()
            self.assertIn("SOURCE_LAUNCHER_LOCK_ORPHANED", output)
            self.assertNotIn("等待采集就绪超时", output)
            self.assertNotIn("collection-launcher.log", output, "must not point at nonexistent own log")
            self.assertEqual(self.events(), [])
            self.assertEqual(lease_path.read_bytes(), before)

    def test_external_preheat_exit_starts_fresh_collection_after_owner_releases(self):
        external = self.external_source()
        p = self.launch()
        time.sleep(.4)
        self.assertNotIn("oos_started", self.events())
        external.terminate(); external.wait(timeout=5)
        (self.root/"allow_ready").touch()
        self.wait_event("oos_started")
        self.assertEqual(self.events().count("source_started"),2)
        p.send_signal(signal.SIGINT)
        self.assertEqual(p.wait(timeout=8),130)

    def test_lock_metadata_publish_grace_then_live_coordinator_preheat(self):
        source = self.root / "collection/continuous_depth"
        source.mkdir(parents=True)
        script = self.root / "source.sh"
        script.write_text(script.read_text().replace(
            'child=""',
            'child=""\nwhile [[ ! -f "$CASE_ROOT/preheat_complete" ]]; do sleep .05; done', 1))
        external = self.launch(["/bin/bash", str(script), "--collect-continuous-depth",
                                "--output-dir", str(source.parent)])
        lease_path = source.parent / "launcher.lock"
        with lease_path.open("a+") as lease:
            fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            p = self.launch()
            output = self.root / "output-1"
            deadline = time.monotonic() + 1.5
            while "核对采集锁归属" not in output.read_text() and time.monotonic() < deadline:
                time.sleep(.02)
            self.assertIn("核对采集锁归属", output.read_text())
            row = joint_oos_restart.processes(external.pid)[external.pid]
            lease.write(json.dumps({"schema_version":"joint_oos_launcher.v1",
                "output_dir":str(source.parent),"launcher":str(script),"owner":row}))
            lease.flush()
            # A valid coordinator may legitimately preheat longer than the
            # short metadata-publication grace without a collector report yet.
            time.sleep(2.3)
            self.assertIsNone(p.poll(), output.read_text())
            self.assertEqual(self.events(), [])
            (self.root / "allow_ready").touch()
            (self.root / "preheat_complete").touch()
            self.wait_event("oos_started")
            self.assertEqual(self.events().count("source_started"), 1)
            p.send_signal(signal.SIGINT)
            self.assertEqual(p.wait(timeout=8), 130)
            self.assertIsNone(external.poll(), "external coordinator must not receive stop")

    def test_owned_rest_cooldown_extends_warmup_budget(self):
        command = self.command[:]
        command[command.index('--startup-timeout-sec') + 1] = '1'
        p = self.launch(command, dict(self.env, SOURCE_COOLDOWN='1'))
        self.wait_event('source_started')
        time.sleep(1.3)
        self.assertIsNone(p.poll())
        self.assertNotIn('oos_started', self.events())
        (self.root / 'allow_ready').touch(); self.wait_event('oos_started')
        p.send_signal(signal.SIGINT); self.assertEqual(p.wait(timeout=8),130)

    def test_external_rest_cooldown_extends_warmup_without_taking_ownership(self):
        deadline_ms=int(time.time()*1000)+3500
        class Status(BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200); self.end_headers()
                self.wfile.write(json.dumps({'cooldown_until_ms':deadline_ms,'cooldown_reason':'http_418'}).encode())
            def log_message(self,*_): pass
        server=ThreadingHTTPServer(('127.0.0.1',0),Status)
        thread=threading.Thread(target=server.serve_forever,daemon=True); thread.start()
        self.addCleanup(server.server_close); self.addCleanup(server.shutdown)
        external=self.external_source()
        command=self.command[:]; command[command.index('--startup-timeout-sec')+1]='1'
        env=dict(self.env,BINANCE_REST_GATEWAY_URL=f'http://127.0.0.1:{server.server_port}')
        p=self.launch(command,env)
        time.sleep(1.3)
        self.assertIsNone(p.poll(),(self.root/'output-1').read_text())
        (self.root/'allow_ready').touch(); self.wait_event('oos_started')
        p.send_signal(signal.SIGINT); self.assertEqual(p.wait(timeout=8),130)
        self.assertIsNone(external.poll())

    @unittest.skipUnless((ROOT / 'target/release/continuous_state_filtered_oos').exists(), 'requires real OOS binary')
    def test_real_oos_binary_cold_start_and_cleanup_without_live_network(self):
        source = self.root / 'collection/continuous_depth'; source.mkdir(parents=True)
        (source / 'identity.json').write_bytes((ROOT / 'logs/continuous_depth_collection_v3/continuous_depth/identity.json').read_bytes())
        command = self.command[:]
        command[command.index('--oos-binary')+1] = str(ROOT / 'target/release/continuous_state_filtered_oos')
        command[command.index('--model-dir')+1] = str(ROOT / 'artifacts/research/continuous_trade_state_gate_20261012_v1')
        (self.root / 'allow_ready').touch()
        p = self.launch(command)
        deadline = time.monotonic()+8
        report = self.root / 'oos/report.json'
        while not report.exists() and time.monotonic()<deadline:
            time.sleep(.05)
        self.assertTrue(report.exists(), (self.root / 'output-0').read_text())
        self.assertEqual(json.loads(report.read_text())['status'],'RUNNING')
        p.send_signal(signal.SIGINT); self.assertEqual(p.wait(timeout=8),130)
        result = json.loads(report.read_text())
        self.assertEqual(result['status'],'STOPPED')
        self.assertEqual(result['predictions'],0)
        self.assertIn('source_stopped',self.events())


if __name__ == "__main__":
    unittest.main()
