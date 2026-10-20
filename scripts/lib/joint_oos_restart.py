#!/usr/bin/env python3
"""Claim a Bash-owned OOS lease, gracefully replacing only its verified owner.

FD 9 belongs to the invoking Bash coordinator. flock survives this helper's exit
because both processes share the open file description. Service children MUST
close FD 9. Lock files are never unlinked: doing so would split lock ownership.
"""
import argparse
import fcntl
import json
import os
from pathlib import Path
import shlex
import signal
import subprocess
import sys
import time


class RestartError(Exception):
    pass


def processes(pid=None):
    selection = ["-p", str(pid)] if pid is not None else ["-ax"]
    result = subprocess.run(
        ["ps", *selection, "-o", "pid=,ppid=,stat=,lstart=,command="],
        capture_output=True, text=True, env={**os.environ, "LC_ALL": "C"},
        timeout=5,
    )
    if result.returncode and result.stderr.strip():
        raise RestartError("无法核对进程身份，拒绝自动重启")
    rows = {}
    for line in result.stdout.splitlines():
        fields = line.strip().split(None, 8)
        if len(fields) != 9:
            raise RestartError("进程身份格式无法识别，拒绝自动重启")
        if fields[2].startswith("Z"):
            continue
        rows[int(fields[0])] = {
            "pid": int(fields[0]), "ppid": int(fields[1]),
            "started": " ".join(fields[3:8]), "command": fields[8],
        }
    return rows


def same_process(saved, current):
    return current is not None and all(
        saved.get(key) == current.get(key) for key in ("pid", "started", "command")
    )


def launcher_command(command, launcher):
    # ps does not quote paths. Compare the complete known path, not a basename
    # substring (nor `bash -c ...`, which could merely mention a launcher).
    return any(command == prefix or command.startswith(prefix + " ") for prefix in
               (f"bash {launcher}", f"/bin/bash {launcher}"))


def executable_matches(command, binary):
    try:
        args = shlex.split(command)
        if args[0] in ("bash", "/bin/bash"):
            args = args[1:]
        return Path(args[0]).is_absolute() and Path(args[0]).resolve() == Path(binary).resolve()
    except (ValueError, IndexError):
        return False


def stop_and_wait(owner, timeout, shared_binaries=()):
    table = processes()
    if owner["pid"] not in table:
        return
    if not same_process(owner, table.get(owner["pid"])):
        raise RestartError("旧进程身份已变化，拒绝发送停止信号")
    captured = {owner["pid"]: owner}
    while True:
        children = {pid: row for pid, row in table.items()
                    if row["ppid"] in captured and pid not in captured
                    and not any(executable_matches(row["command"], binary)
                                for binary in shared_binaries)}
        if not children:
            break
        captured.update(children)
    # Recheck immediately before signalling. Never signal a whole process group.
    if not same_process(owner, processes(owner["pid"]).get(owner["pid"])):
        raise RestartError("旧进程身份已变化，拒绝发送停止信号")
    print(f'[重启] 正在关闭旧 OOS 会话 · pid={owner["pid"]} · 等待保存检查点', flush=True)
    try:
        os.kill(owner["pid"], signal.SIGTERM)
    except ProcessLookupError:
        pass
    deadline = time.monotonic() + timeout
    while True:
        table = processes()
        if not any(same_process(row, table.get(pid)) for pid, row in captured.items()):
            print("[重启] 旧会话已退出 · 保留原有样本", flush=True)
            return
        if time.monotonic() >= deadline:
            raise RestartError("旧会话退出超时；本次不启动、不强杀、不删除 runtime.lock")
        time.sleep(.1)


def legacy_owner(output, collector, launcher):
    lock = output / "runtime.lock"
    try:
        pid = int(lock.read_text().strip())
        if pid <= 1:
            raise ValueError()
    except FileNotFoundError:
        return None
    except ValueError as error:
        raise RestartError("runtime.lock 内容无效，拒绝自动停止；原文件保留") from error
    row = processes(pid).get(pid)
    if row is None:
        # The recorder owns stale-lock recovery; this helper never deletes it.
        return None
    try:
        args = shlex.split(row["command"])
        if args[0] in ("bash", "/bin/bash"):
            args = args[1:]
        path = args[args.index("--output-dir") + 1]
        matches = (executable_matches(row["command"], collector) and Path(path).is_absolute()
                   and Path(path).resolve() == output)
    except (ValueError, IndexError):
        matches = False
    if not matches:
        raise RestartError(f"runtime.lock 指向非本目录的 OOS 进程，拒绝停止 · pid={pid}")
    parent = processes(row["ppid"]).get(row["ppid"])
    if parent is not None and launcher_command(parent["command"], launcher):
        return row, parent
    # Directly launched recorder: stop only it, never its terminal/shared parent.
    return row, None


def claim(args):
    output = Path(args.output_dir).resolve()
    launcher = str(Path(args.launcher).resolve())
    own = processes(args.owner_pid).get(args.owner_pid)
    if own is None or not launcher_command(own["command"], launcher):
        raise RestartError("新启动器身份无法确认，拒绝接管")
    # Serialize takeover attempts, including the metadata publication interval.
    # Persistent inode + flock avoids mkdir/unlink stale-owner recovery races.
    with (output / "launcher.restart.lock").open("a+") as takeover:
        try:
            fcntl.flock(takeover, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as error:
            raise RestartError("同目录已有重启正在进行，请等待它结束后重试") from error
        try:
            fcntl.flock(args.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            if getattr(args, "no_replace", False):
                raise RestartError("采集启动器已被占用；本次不替换、不发送停止信号")
            try:
                saved = json.loads(os.pread(args.fd, 65536, 0))
                old = saved["owner"]
                if (saved["schema_version"] != "joint_oos_launcher.v1"
                        or saved["output_dir"] != str(output)
                        or saved["launcher"] != launcher
                        or not launcher_command(old["command"], saved["launcher"])):
                    raise ValueError()
                current = processes(old["pid"]).get(old["pid"])
                if not same_process(old, current):
                    raise ValueError()
            except (ValueError, KeyError, TypeError) as error:
                raise RestartError("启动器锁的身份无法确认，拒绝停止任何进程") from error
            stop_and_wait(old, args.timeout_sec, (args.gateway,))
            try:
                fcntl.flock(args.fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as error:
                raise RestartError("旧启动器锁仍被持有，本次不启动") from error

        # Also cover the recorder started before the coordinator lease existed.
        legacy = legacy_owner(output, Path(args.collector).resolve(), launcher)
        if legacy is not None:
            if getattr(args, "no_replace", False):
                raise RestartError("采集进程已存在；本次不替换、不发送停止信号")
            recorder, parent = legacy
            # A pre-change coordinator can have a force-after-grace cleanup.
            # Let the durable recorder exit BEFORE asking that coordinator to
            # stop, rather than start its old forced-cleanup timer prematurely.
            stop_and_wait(recorder, args.timeout_sec, (args.gateway,))
            if parent is not None:
                stop_and_wait(parent, args.timeout_sec, (args.gateway,))
        payload = json.dumps({"schema_version": "joint_oos_launcher.v1",
                              "output_dir": str(output), "launcher": launcher,
                              "owner": own}).encode() + b"\n"
        os.lseek(args.fd, 0, os.SEEK_SET)
        os.ftruncate(args.fd, 0)
        os.write(args.fd, payload)
        os.fsync(args.fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--fd", type=int, required=True)
    parser.add_argument("--owner-pid", type=int, required=True)
    parser.add_argument("--output-dir", required=True)
    parser.add_argument("--launcher", required=True)
    parser.add_argument("--collector", required=True)
    parser.add_argument("--gateway", required=True)
    parser.add_argument("--timeout-sec", type=float, default=60)
    parser.add_argument("--no-replace", action="store_true")
    args = parser.parse_args()
    try:
        claim(args)
    except (RestartError, OSError, subprocess.SubprocessError) as error:
        print(f"[失败] {error}", file=sys.stderr)
        return 78
    except KeyboardInterrupt:
        return 130
    return 0


if __name__ == "__main__":
    sys.exit(main())
