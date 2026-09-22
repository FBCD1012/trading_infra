"""Bounded real-market diagnostic, no RAW/OOS/training/trade launcher."""
import argparse
import tempfile
import collections
import hashlib
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import time
import urllib.request

PROJECT = Path('/Users/dongqing/trading_system')
parser = argparse.ArgumentParser(description="Isolated real-market compute-tail evidence; no RAW/OOS/trading")
parser.add_argument("--binary", type=Path, required=True)
parser.add_argument("--duration", type=int, default=900)
args = parser.parse_args()
if not args.binary.is_absolute() or not args.binary.is_file():
    parser.error("--binary must name an existing absolute diagnostic binary")
if args.duration < 1 or args.duration > 900:
    parser.error("duration must be 1..900 seconds")
ROOT = Path(tempfile.mkdtemp(prefix="compute-tail-", dir=PROJECT / "logs/diagnostics"))
SESSION = ROOT.name
DURATION = args.duration
print("EVIDENCE " + str(ROOT), flush=True)
opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
owned = []
report = {'session': SESSION, 'duration_requested_s': DURATION, 'owned': [], 'errors': [], 'feed_samples': {}}
stop_requested = False

def stopping(signum, frame):
    global stop_requested
    stop_requested = True

signal.signal(signal.SIGINT, stopping)
signal.signal(signal.SIGTERM, stopping)

def request(url):
    with opener.open(url, timeout=2) as response:
        return json.load(response)

def launch(name, arguments, env):
    log = (ROOT / (name + '.log')).open('w')
    try:
        child = subprocess.Popen(arguments, cwd=ROOT, env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    finally:
        log.close()
    owned.append((name, child))
    report['owned'].append({'name': name, 'pid': child.pid})
    print(f'STARTED {name} pid={child.pid}', flush=True)
    return child

def alive():
    if stop_requested:
        raise InterruptedError('diagnostic stop requested')
    for name, child in owned:
        if child.poll() is not None:
            raise RuntimeError(f'{name} exited early: {child.returncode}')

env = os.environ.copy()
env.update(TRADING_RUNTIME_ROOT=str(ROOT), TRADING_SESSION_ID=SESSION,
           TRADING_OBSERVABILITY_DIR=str(ROOT / 'logs/observability'),
           TRADING_OBSERVABILITY_TERMINAL='0', TRADING_OBSERVABILITY_DEBUG='1',
           RUST_LOG='info,trading_runtime::liquidity_driver=debug,trading_runtime::liquidity_analysis_worker=debug,trading_runtime::liquidity_wall_publication=debug',
           BINANCE_REST_GATEWAY_URL='http://127.0.0.1:18787',
           BINANCE_REST_CALLER_ID=SESSION)
for key in ('TRADING_TRACE_MODULES', 'TRADING_TRACE_DURATION_SECS'):
    env.pop(key, None)

try:
    gateway_url = env['BINANCE_REST_GATEWAY_URL']
    try:
        gateway_health = request(gateway_url + '/v1/health')
    except urllib.error.URLError as error:
        if not isinstance(error.reason, ConnectionRefusedError):
            raise
        gateway_env = env.copy()
        gateway_env.update(BINANCE_REST_GATEWAY_BIND='127.0.0.1:18787',
                           BINANCE_REST_PROXY_URL='http://127.0.0.1:7897',
                           BINANCE_REST_GATEWAY_STATE_PATH=str(PROJECT / 'logs/binance_rest_gateway_state.json'))
        launch('gateway', [str(PROJECT / 'target/release/binance_rest_gateway')], gateway_env)
        deadline = time.monotonic() + 20
        while True:
            alive()
            try:
                gateway_health = request(gateway_url + '/v1/health')
                break
            except urllib.error.URLError:
                if time.monotonic() >= deadline:
                    raise TimeoutError('shared gateway readiness timeout')
                time.sleep(0.2)
    if gateway_health.get('protocol') != 'binance-rest-gateway-v2':
        raise RuntimeError('existing gateway protocol mismatch; will not replace it')
    report['gateway_before'] = request(gateway_url + '/v1/status')
    cooldown = report['gateway_before'].get('cooldown_until_ms')
    if cooldown and cooldown > time.time() * 1000:
        raise RuntimeError('shared gateway cooling down; will not bypass protection')
    with socket.socket() as reserve:
        reserve.bind(('127.0.0.1', 0))
        port = reserve.getsockname()[1]
    report['liquidity_port'] = port
    binary = args.binary
    report['binary_sha256'] = hashlib.file_digest(binary.open('rb'), 'sha256').hexdigest()
    with (PROJECT / 'config.yaml').open('rb') as config_file:
        report['config_sha256'] = hashlib.file_digest(config_file, 'sha256').hexdigest()
    launch('liquidity', [str(binary), 'liquidity-serve', '--config', str(PROJECT / 'config.yaml'),
                         '--bind', f'127.0.0.1:{port}', '--interval-ms', '500'], env)
    base = f'http://127.0.0.1:{port}'
    startup = time.monotonic()
    while True:
        alive()
        try:
            initial_health = request(base + '/v1/liquidity/health')
            break
        except urllib.error.URLError:
            if time.monotonic() - startup > 90:
                raise TimeoutError('liquidity HTTP readiness timeout')
            time.sleep(0.2)
    report['initial_health'] = initial_health
    start = time.monotonic()
    report['start_epoch_ms'] = int(time.time() * 1000)
    seen = collections.defaultdict(set)
    samples = collections.defaultdict(list)
    next_progress = 0
    observations = 0
    with (ROOT / 'timing_samples.jsonl').open('w') as output:
        while time.monotonic() - start < DURATION:
            alive()
            elapsed = time.monotonic() - start
            try:
                snapshot = request(base + '/v1/liquidity/snapshot')
                latency = snapshot.get('snapshot', {}).get('latency', {})
                record = {'elapsed_s': elapsed, 'generated_at': snapshot.get('generated_at'), 'latency': latency}
                output.write(json.dumps(record) + '\n')
                observations += 1
                for feed in ('depth', 'agg_trade', 'book_ticker'):
                    item = latency.get(feed)
                    if not isinstance(item, dict):
                        continue
                    identity = item.get('local_received_at')
                    timing = item.get('timing_v2')
                    if not identity or identity in seen[feed] or not isinstance(timing, dict):
                        continue
                    if timing.get('processing_latency_us') is None:
                        continue
                    seen[feed].add(identity)
                    samples[feed].append({'identity': identity, 'timing': timing})
                if elapsed >= next_progress:
                    print(f'LIVE elapsed={elapsed:.1f}s snapshots={observations} measured=' + str({k: len(v) for k,v in samples.items()}), flush=True)
                    next_progress += 30
            except (urllib.error.URLError, TimeoutError) as error:
                report['errors'].append({'elapsed_s': elapsed, 'error': str(error)})
            time.sleep(0.5)
    report['observed_s'] = time.monotonic() - start
    report['http_snapshots'] = observations
    report['feed_samples'] = samples
    report['final_health'] = request(base + '/v1/liquidity/health')
    report['gateway_after'] = request(gateway_url + '/v1/status')
    report['status'] = 'observation_completed'
except Exception as error:
    report['status'] = 'failed'
    report['failure'] = str(error)
    print('FAILED ' + str(error), flush=True)
finally:
    for name, child in reversed(owned):
        if child.poll() is None:
            child.send_signal(signal.SIGTERM)
        try:
            child.wait(timeout=45)
            forced = False
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait(timeout=5)
            forced = True
        report.setdefault('exits', []).append({'name': name, 'pid': child.pid, 'code': child.returncode, 'forced': forced})
        print(f'EXIT {name} code={child.returncode} forced={forced}', flush=True)
    report['end_epoch_ms'] = int(time.time() * 1000)
    with (ROOT / 'report.json').open('w') as output:
        json.dump(report, output, indent=2)
    print('REPORT ' + str(ROOT / 'report.json'), flush=True)

raise SystemExit(0 if report.get('status') == 'observation_completed' else 1)
