"""Fail-closed launcher ownership; no signalling or ledger modification.

flock leases are held by the Bash parent's open descriptions (FDs 8/9).
Only the composed CLI coordinator inherits them; service children close both.
"""
import fcntl
import os
from pathlib import Path
import shlex
import subprocess
import sys


def legacy_owners(output, supervisor):
    lock = output / "runtime.lock"
    if lock.exists():
        raw = lock.read_text().strip()
        if not raw.isdigit() or int(raw) <= 1:
            raise RuntimeError(f"无法确认旧运行锁身份: {lock}")
        try:
            os.kill(int(raw), 0)
        except ProcessLookupError:
            pass
        else:
            raise RuntimeError(f"旧多链消费者仍在运行 pid={raw}；请先在原终端 Ctrl-C")
    # Older supervisors have no PID lock. Match their exact output paths, not
    # merely a process name, so unrelated instances are never blocked/killed.
    listing = subprocess.run(["ps", "-axo", "pid=,args="], check=True,
                             capture_output=True, text=True).stdout
    for line in listing.splitlines():
        pid, _, command = line.strip().partition(" ")
        try:
            args = shlex.split(command)
        except ValueError:
            continue
        for flag, name in [("--state-path", "state.json"), ("--output-path", "status.json")]:
            if flag in args and args.index(flag) + 1 < len(args):
                path = Path(args[args.index(flag) + 1]).resolve()
                if path == supervisor / name:
                    raise RuntimeError(f"该目录的旧监督器仍在运行 pid={pid}；请先停止原多链入口")


def inherited(paths):
    for fd, path in zip((8, 9), paths):
        try:
            if not os.path.samestat(os.fstat(fd), path.stat()):
                return False
        except OSError:
            return False
    for fd in (8, 9):
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    return True


def main():
    mode, out, sup = sys.argv[1:]
    output, supervisor = Path(out).resolve(), Path(sup).resolve()
    paths = [output / ".launcher.lease", supervisor / ".launcher.lease"]
    if mode == "acquire":
        if not inherited(paths):
            raise RuntimeError("启动租约描述符不匹配")
        return 0
    if mode == "inherited":
        return 0 if inherited(paths) else 1
    if mode != "check":
        raise RuntimeError("未知租约操作")
    legacy_owners(output, supervisor)
    if not inherited(paths):
        for path in paths:
            if path.exists():
                with path.open("rb") as handle:
                    fcntl.flock(handle, fcntl.LOCK_EX | fcntl.LOCK_NB)
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"[占用] 多链启动保护: {error}；未启动或替换采集进程", file=sys.stderr)
        sys.exit(75)
