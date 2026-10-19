"""Own collection -> readiness -> frozen OOS; never fit, trade, unlink locks or kill writers."""
import argparse
import fcntl
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shlex
import signal
import subprocess
import sys
import threading
import time
from urllib.parse import urlsplit

from joint_oos_restart import RestartError, executable_matches, launcher_command, processes, same_process

ROOT = Path(__file__).resolve().parents[2]
READY = {"COLLECTING", "PREDICTED", "RESEARCH_INPUT_HEALTHY_WAITING_NEXT_WINDOW"}
LOCK_OWNER_PUBLISH_GRACE_SEC = 2.0
GENERATION_KEY = re.compile(r"\Amodel-[0-9a-f]{64}-build-[0-9a-f]{64}\Z")


def read_report(source):
    path = source / "report.json"
    try:
        if path.stat().st_size > 2 * 1024 * 1024:
            raise RuntimeError("采集报告异常偏大")
        return json.loads(path.read_text())
    except (FileNotFoundError, json.JSONDecodeError):
        return {}


def source_reason(report):
    if not report:
        return "等待首份采集报告"
    if report.get("schema_version") != "continuous_depth_collection.v2" or report.get("actionable") is not False:
        return "等待兼容的研究采集协议"
    if report.get("runtime_status") not in READY:
        return "采集状态 " + str(report.get("runtime_status"))
    now = int(time.time() * 1000)
    for label, value in [("采集报告", report.get("updated_at_ms")),
                         ("行情接收", (report.get("stats") or {}).get("last_receipt_ms"))]:
        if type(value) is not int or not 0 < value <= now or now - value > 30000:
            return label + "未就绪/过期"
    return None


def collector_owner(report, args):
    pid = report.get("collector_pid")
    if type(pid) is not int or pid <= 1:
        return None
    row = processes(pid).get(pid)
    if row is None or not executable_matches(row["command"], args.collector_binary):
        return None
    try:
        command = shlex.split(row["command"])
        output = Path(command[command.index("--output-dir") + 1]).resolve()
        if "--collect-continuous-depth" in command and output == args.collection.parent:
            return row
    except (ValueError, IndexError):
        pass
    raise RuntimeError("采集进程身份与目录不一致；不替换、不停止")


def lock_busy(path):
    try:
        with path.open("r+") as f:
            try:
                fcntl.flock(f, fcntl.LOCK_EX | fcntl.LOCK_NB)
                return False
            except BlockingIOError:
                return True
    except FileNotFoundError:
        return False


def launcher_owner(args):
    """Busy flock alone is not proof of a live coordinator (daemon FD leaks)."""
    path = args.collection.parent / "launcher.lock"
    try:
        with path.open("rb") as stream:
            payload = stream.read(65537)
        if len(payload) > 65536:
            return None
        saved = json.loads(payload)
        owner = saved["owner"]
        launcher = saved["launcher"]
        allowed = {str(args.collection_launcher.resolve()),
                   str(ROOT / "scripts/start_fixed_joint_probability_live.sh")}
        if (saved["schema_version"] != "joint_oos_launcher.v1"
                or saved["output_dir"] != str(args.collection.parent)
                or launcher not in allowed or type(owner["pid"]) is not int or owner["pid"] <= 1
                or not isinstance(owner["command"], str)
                or not launcher_command(owner["command"], launcher)):
            return None
        current = processes(owner["pid"]).get(owner["pid"])
        return current if same_process(owner, current) else None
    except (FileNotFoundError, ValueError, KeyError, TypeError):
        # Metadata can briefly be incomplete between acquiring and publishing.
        return None


def log_tail(path, start):
    try:
        with path.open("rb") as f:
            f.seek(0, 2)
            f.seek(max(start, f.tell() - 16384))
            return f.read().decode(errors="replace")
    except OSError:
        return ""


def shared_cooldown_until():
    """Read only the local gateway. No proxy, redirects or direct exchange requests."""
    connection = None
    try:
        default = "http://" + os.environ.get("BINANCE_REST_GATEWAY_BIND", "127.0.0.1:18787")
        url = urlsplit(os.environ.get("BINANCE_REST_GATEWAY_URL", default))
        if (url.scheme != "http" or url.hostname not in ("localhost", "127.0.0.1")
                or url.username or url.password or url.path not in ("", "/") or url.query or url.fragment):
            return 0
        connection = http.client.HTTPConnection(url.hostname, url.port or 80, timeout=1)
        connection.request("GET", "/v1/status")
        response = connection.getresponse()
        if response.status != 200:
            return 0
        payload = response.read(65537)
        if len(payload) > 65536:
            return 0
        status = json.loads(payload)
        until = status.get("cooldown_until_ms") if isinstance(status, dict) else None
        return until if type(until) is int and until > 0 else 0
    except (OSError, ValueError, http.client.HTTPException):
        return 0
    finally:
        if connection is not None:
            connection.close()


def resolve_collection(args):
    """Bind an implicit collection path to the collector's immutable generation."""
    if args.collection is not None:
        args.collection = args.collection.resolve()
        return None
    command = [
        str(args.collector_binary),
        "--artifact",
        str(args.model_dir / "producer_model.json"),
        "--output-dir",
        str(args.collection_generation_root),
        "--collect-continuous-depth",
        "--print-collection-generation-key",
    ]
    try:
        result = subprocess.run(
            command,
            cwd=ROOT,
            env=dict(os.environ, TRADING_RUNTIME_ROOT=str(args.runtime_root)),
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except subprocess.TimeoutExpired as error:
        raise RuntimeError("采集代际身份查询超时；未启动任何子进程") from error
    key = result.stdout.strip()
    if result.returncode != 0:
        detail = (result.stderr or result.stdout).strip()
        raise RuntimeError(f"采集代际身份查询失败 exit={result.returncode}: {detail[-1000:]}")
    if GENERATION_KEY.fullmatch(key) is None:
        raise RuntimeError(f"无效采集代际身份：{key!r}；未启动任何子进程")
    generation = (args.collection_generation_root / key).resolve()
    args.collection = generation / "continuous_depth"
    return key


def sha256_file(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def resolve_output(args, collection_generation_key):
    """Use one append-only OOS ledger per complete frozen runtime identity."""
    if args.output_dir is not None:
        args.output_dir = args.output_dir.resolve()
        return None
    model_files = {
        name: sha256_file(args.model_dir / (name + ".json"))
        for name in ["bases", "joint", "model", "prior_model", "producer_model"]
    }
    descriptor = {
        "schema_version": "continuous_state_launcher_output.v1",
        "collection": str(args.collection),
        "collection_generation_key": collection_generation_key,
        "model_files": model_files,
        "oos_binary_sha256": sha256_file(args.oos_binary),
    }
    encoded = json.dumps(descriptor, sort_keys=True, separators=(",", ":")).encode()
    key = "state-" + hashlib.sha256(encoded).hexdigest()
    args.output_dir = (args.output_generation_root / key).resolve()
    return key


class Launcher:
    def __init__(self, args):
        self.args = args
        self.stop = threading.Event()
        self.source = None
        self.evidence = None
        self.oos = None
        self.source_owner = None
        self.log = args.output_dir / "collection-launcher.log"
        self.log_start = 0

    def signal(self, *_):
        self.stop.set()

    def drain(self, child, name):
        if child is None:
            return True
        if child.poll() is None:
            print(f"[停止] {name} · 保存检查点，不强杀写线程", flush=True)
            child.terminate()
        try:
            code = child.wait(timeout=self.args.shutdown_timeout_sec)
        except subprocess.TimeoutExpired:
            print(f"[停止未完成] {name} pid={child.pid} 尚未退出；数据与锁保留", file=sys.stderr, flush=True)
            return False
        if code not in (0, 130, 143, -signal.SIGINT, -signal.SIGTERM):
            print(f"[退出异常] {name} 退出码={code}；请检查日志", file=sys.stderr, flush=True)
            return False
        return True

    def start_collection(self):
        env = dict(os.environ, TRADING_RUNTIME_ROOT=str(self.args.runtime_root),
                   FIXED_JOINT_WALL_CANDIDATE="", PROCESS_STOP_REPORT_OWNER="outer", PROCESS_STOP_FORCE="0",
                   BINANCE_REST_GATEWAY_NO_REPLACE="1")
        # Explicit arguments win over stale shell exports from previous models.
        command = ["/bin/bash", str(self.args.collection_launcher), "--collect-continuous-depth", "--no-replace",
                   "--artifact", str(self.args.model_dir / "producer_model.json"),
                   "--output-dir", str(self.args.collection.parent),
                   "--collector-binary", str(self.args.collector_binary)]
        self.log_start = self.log.stat().st_size if self.log.exists() else 0
        with self.log.open("ab") as out:
            self.source = subprocess.Popen(command, cwd=ROOT, env=env, stdout=out, stderr=out,
                                           start_new_session=True)
        print(f"[启动] 连续半径采集及必要行情源 · pid={self.source.pid} · 日志 {self.log}", flush=True)

    def start_evidence_sidecar(self):
        command = [str(self.args.evidence_sidecar_binary),
                   "--input-dir", str(self.args.evidence_inbox),
                   "--output-dir", str(self.args.evidence_output)]
        self.evidence = subprocess.Popen(
            command,
            cwd=ROOT,
            env=dict(os.environ, TRADING_RUNTIME_ROOT=str(self.args.runtime_root)),
            start_new_session=True,
        )
        print(f"[启动] 规范证据持久化旁路 · pid={self.evidence.pid} · 不启动第二行情源", flush=True)

    def wait_ready(self):
        deadline = time.monotonic() + self.args.startup_timeout_sec
        last_reason, last_print = None, 0
        next_gateway_check, external_cooldown = 0, 0
        unverified_lock_since = None
        while not self.stop.is_set():
            if self.source is not None and self.source.poll() is not None:
                raise RuntimeError("采集启动器退出；" + log_tail(self.log, self.log_start)[-2500:])
            report = read_report(self.args.collection)
            owner = collector_owner(report, self.args)
            reason = source_reason(report)
            if self.source is None and owner is None:
                lease = self.args.collection.parent / "launcher.lock"
                if lock_busy(lease):
                    if launcher_owner(self.args) is None:
                        if unverified_lock_since is None:
                            unverified_lock_since = time.monotonic()
                        if time.monotonic() - unverified_lock_since >= LOCK_OWNER_PUBLISH_GRACE_SEC:
                            raise RuntimeError(
                                f"SOURCE_LAUNCHER_LOCK_ORPHANED：采集锁被占用，但无可确认的启动器/采集进程；"
                                f"可能被旧子进程继承。锁 {lease}；不删除锁、不停止未知持有者")
                        reason = "核对采集锁归属（尚不能确认预热进程）"
                    else:
                        unverified_lock_since = None
                else:
                    # The reused owner may have been draining when we attached.
                    # No-replace in the inner launcher protects the claim race.
                    if self.stop.is_set():
                        return False
                    print("[恢复] 原采集已退出且锁已释放；启动必要采集", flush=True)
                    self.start_collection()
                    unverified_lock_since = None
                    deadline = time.monotonic() + self.args.startup_timeout_sec
                    continue
            else:
                unverified_lock_since = None
            if reason is None and owner is not None:
                self.source_owner = owner
                print(f"[就绪] 采集报告、行情接收和进程身份均通过 · pid={owner['pid']}", flush=True)
                return True
            reason = reason or "等待采集进程身份确认"
            # The existing source launcher owns REST cooldown, including extensions.
            # Extend startup budget only with its explicit, future cooldown deadline.
            if self.source is not None:
                matches = re.findall(r"cooldown_until_ms=(\d+)", log_tail(self.log, self.log_start))
                if matches:
                    remaining = int(matches[-1]) / 1000 - time.time()
                    if remaining > 0:
                        deadline = max(deadline, time.monotonic() + remaining + self.args.startup_timeout_sec)
                        reason = "REST冷却，到期自动继续（详见采集日志）"
            else:
                if time.monotonic() >= next_gateway_check:
                    external_cooldown = shared_cooldown_until()
                    next_gateway_check = time.monotonic() + 2
                remaining = external_cooldown / 1000 - time.time()
                if remaining > 0:
                    deadline = max(deadline, time.monotonic() + remaining + self.args.startup_timeout_sec)
                    reason = "共享REST冷却，到期自动继续；外部采集不接管"
            now = time.monotonic()
            if now >= deadline:
                evidence = (f"日志 {self.log}" if self.source is not None else
                            f"外部采集报告 {self.args.collection / 'report.json'}；启动器锁 {self.args.collection.parent / 'launcher.lock'}")
                raise RuntimeError("等待采集就绪超时：" + reason + "；" + evidence)
            if reason != last_reason or now - last_print >= 15:
                print(f"[等待] {reason}｜尚未启动模型｜Ctrl-C退出", flush=True)
                last_reason, last_print = reason, now
            self.stop.wait(.2)
        return False

    def run(self):
        code = 0
        try:
            report = read_report(self.args.collection)
            owner = collector_owner(report, self.args)
            busy = lock_busy(self.args.collection.parent / "launcher.lock")
            # An old PID lock is checked by the established launcher's no-replace
            # path as well, closing the race between this observation and launch.
            if owner is not None or busy:
                print("[检查] 已有采集进程或启动锁；验证就绪与归属，不接管外部进程", flush=True)
            else:
                self.start_collection()
            if not self.wait_ready():
                raise InterruptedError("operator stop during warmup")
            if self.stop.is_set():
                raise InterruptedError("operator stop before OOS")
            if not self.args.evidence_inbox.is_dir():
                raise RuntimeError(f"规范证据 inbox 尚未建立：{self.args.evidence_inbox}")
            self.start_evidence_sidecar()
            command = [str(self.args.oos_binary), "--model-dir", str(self.args.model_dir),
                       "--collection", str(self.args.collection), "--output-dir", str(self.args.output_dir),
                       "--evidence-dir", str(self.args.evidence_output)]
            self.oos = subprocess.Popen(command, cwd=ROOT, env=dict(os.environ,
                TRADING_RUNTIME_ROOT=str(self.args.runtime_root)), start_new_session=True)
            last_owner_check = 0
            while not self.stop.wait(.2):
                if self.oos.poll() is not None:
                    code = self.oos.returncode
                    break
                if self.source is not None and self.source.poll() is not None:
                    raise RuntimeError("自有采集启动器退出：" + log_tail(self.log, self.log_start)[-2500:])
                if self.evidence is not None and self.evidence.poll() is not None:
                    raise RuntimeError(f"规范证据旁路退出：exit={self.evidence.returncode}")
                if time.monotonic() - last_owner_check >= 2:
                    current = processes(self.source_owner["pid"]).get(self.source_owner["pid"])
                    if not same_process(self.source_owner, current):
                        raise RuntimeError("已核实的采集进程已退出或身份改变；停止OOS，不重放旧输入")
                    last_owner_check = time.monotonic()
            if self.stop.is_set():
                code = 130
        except InterruptedError:
            code = 130
        except (RuntimeError, OSError, ValueError, RestartError, subprocess.SubprocessError) as error:
            print(f"[失败] {error}", file=sys.stderr, flush=True)
            code = 1
        finally:
            # Only direct children: the existing collection coordinator owns its
            # durable descendants. Reused producers/shared gateway never get signals.
            consumer_ok = self.drain(self.oos, "OOS")
            evidence_ok = self.drain(self.evidence, "规范证据旁路")
            source_ok = self.drain(self.source, "行情与采集")
            if not consumer_ok or not evidence_ok or not source_ok:
                if code in (0, 130, 143):
                    code = 1
            elif self.oos is not None or self.source is not None:
                print("[停止] 所有自有进程已安全退出；外部采集与历史样本保留", flush=True)
        return code


def main():
    runtime = Path(os.environ.get("TRADING_RUNTIME_ROOT", ROOT)).resolve()
    parser = argparse.ArgumentParser(description="一条命令：采集/复用 → 就绪等待 → 连续半径状态门控 Future OOS；仅研究、不下单")
    defaults = {
        "model-dir": runtime / "artifacts/research/continuous_trade_state_gate_20261012_v1",
        "oos-binary": runtime / "target/release/continuous_state_filtered_oos",
        "evidence-sidecar-binary": runtime / "target/release/microstructure_evidence_live",
        "collector-binary": runtime / "target/release/fixed_joint_probability_oos",
        "collection-launcher": ROOT / "scripts/start_continuous_depth_collection_live.sh",
    }
    for name, default in defaults.items():
        parser.add_argument("--" + name, type=Path, default=default)
    parser.add_argument("--collection", type=Path)
    parser.add_argument("--output-dir", type=Path)
    parser.add_argument(
        "--collection-generation-root",
        type=Path,
        default=runtime / "logs/continuous_depth_collection_generations",
    )
    parser.add_argument(
        "--output-generation-root",
        type=Path,
        default=runtime / "logs/continuous_state_future_oos_generations",
    )
    parser.add_argument("--evidence-inbox", type=Path)
    parser.add_argument("--evidence-output", type=Path)
    parser.add_argument("--startup-timeout-sec", type=float, default=300)
    parser.add_argument("--shutdown-timeout-sec", type=float, default=60)
    args = parser.parse_args()
    args.runtime_root = runtime
    for name in defaults:
        key = name.replace("-", "_")
        setattr(args, key, getattr(args, key).resolve())
    args.collection_generation_root = args.collection_generation_root.resolve()
    args.output_generation_root = args.output_generation_root.resolve()
    if not (0 < args.startup_timeout_sec <= 86400 and 0 < args.shutdown_timeout_sec <= 300):
        parser.error("timeouts must be positive and bounded")
    try:
        generation_key = resolve_collection(args)
        for p in [args.oos_binary, args.evidence_sidecar_binary, args.collector_binary]:
            if not p.is_file() or not os.access(p, os.X_OK):
                raise RuntimeError(f"缺少可执行文件 {p}；先构建，不在实时启动中编译")
        for p in [args.collection_launcher, *[args.model_dir / (n + ".json")
                  for n in ["model", "producer_model", "prior_model", "bases", "joint"]]]:
            if not p.is_file():
                raise RuntimeError(f"缺少文件 {p}")
        output_key = resolve_output(args, generation_key)
        args.evidence_inbox = (args.evidence_inbox or args.collection / "canonical_evidence_inbox").resolve()
        args.evidence_output = (args.evidence_output or args.output_dir / "canonical_evidence_sidecar").resolve()
        if generation_key is not None or output_key is not None:
            print(
                f"[目录] 采集 {generation_key or '显式目录'}｜OOS {output_key or '显式目录'}｜旧目录只读保留",
                flush=True,
            )
        if args.collection in args.output_dir.parents or args.output_dir in args.collection.parents or args.collection == args.output_dir:
            raise RuntimeError("采集与OOS目录必须分开")
        args.output_dir.mkdir(parents=True, exist_ok=True)
        with (args.output_dir / "operator.lock").open("a+") as lease:
            try:
                fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise RuntimeError("该OOS启动器已运行；不重复启动、不删除锁") from error
            if lock_busy(args.output_dir / "runtime.lock"):
                raise RuntimeError("该OOS模型进程已运行；先正常关闭，不重复启动")
            launcher = Launcher(args)
            for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
                signal.signal(sig, launcher.signal)
            print("[启动器] 成交＋连续半径状态门控 · 仅显示方向概率≥56% · 持续采集 · RESEARCH ONLY · NO TRADE", flush=True)
            return launcher.run()
    except (RuntimeError, OSError, ValueError, RestartError) as error:
        print(f"[失败] {error}", file=sys.stderr, flush=True)
        return 78


if __name__ == "__main__":
    sys.exit(main())
