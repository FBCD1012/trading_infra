import os
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
PROCESS_TREE_LIB = ROOT / "scripts/lib/process_tree.sh"


def process_exists(pid: int) -> bool:
    result = subprocess.run(
        ["ps", "-p", str(pid), "-o", "pid="],
        check=False,
        capture_output=True,
        text=True,
    )
    return bool(result.stdout.strip())


class ProcessTreeShutdownTests(unittest.TestCase):
    def test_stop_process_tree_reaps_descendant_that_ignores_term(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            temp = Path(temp_dir)
            root_pid_file = temp / "root.pid"
            child_pid_file = temp / "child.pid"
            program = temp / "tree.py"
            program.write_text(
                textwrap.dedent(
                    f"""
                    import os
                    import signal
                    import subprocess
                    import sys
                    import time

                    if sys.argv[1] == "child":
                        signal.signal(signal.SIGTERM, signal.SIG_IGN)
                        signal.signal(signal.SIGINT, signal.SIG_IGN)
                        Path = __import__("pathlib").Path
                        Path({str(child_pid_file)!r}).write_text(str(os.getpid()))
                        while True:
                            time.sleep(1)

                    child = subprocess.Popen([sys.executable, __file__, "child"])
                    Path = __import__("pathlib").Path
                    Path({str(root_pid_file)!r}).write_text(str(os.getpid()))
                    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
                    while True:
                        time.sleep(1)
                    """
                ),
                encoding="utf-8",
            )

            command = textwrap.dedent(
                f"""
                source {str(PROCESS_TREE_LIB)!r}
                {sys.executable!r} {str(program)!r} root &
                root_pid=$!
                for _ in $(seq 1 100); do
                  [[ -s {str(child_pid_file)!r} ]] && break
                  sleep 0.02
                done
                stop_process_tree "$root_pid" 0.2
                """
            )
            result = subprocess.run(
                ["bash", "-c", command],
                cwd=ROOT,
                check=False,
                capture_output=True,
                text=True,
                timeout=5,
            )

            root_pid = int(root_pid_file.read_text(encoding="utf-8"))
            child_pid = int(child_pid_file.read_text(encoding="utf-8"))
            try:
                self.assertEqual(result.returncode, 0, result.stderr)
                deadline = time.monotonic() + 2.5
                while time.monotonic() < deadline and (
                    process_exists(root_pid) or process_exists(child_pid)
                ):
                    time.sleep(0.02)
                self.assertFalse(process_exists(root_pid), "root process survived shutdown")
                self.assertFalse(process_exists(child_pid), "descendant survived shutdown")
            finally:
                for pid in (child_pid, root_pid):
                    if process_exists(pid):
                        os.kill(pid, 9)

    def test_repeated_interrupt_cannot_abort_cleanup_coordinator(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            temp = Path(temp_dir)
            cleanup_started = temp / "cleanup.started"
            cleanup_finished = temp / "cleanup.finished"
            child_pid_file = temp / "child.pid"
            harness = temp / "harness.sh"
            harness.write_text(
                textwrap.dedent(
                    f"""
                    #!/usr/bin/env bash
                    set -euo pipefail
                    source {str(PROCESS_TREE_LIB)!r}
                    child_pid=""

                    cleanup() {{
                      local status="${{1:-$?}}"
                      printf started > {str(cleanup_started)!r}
                      begin_process_cleanup
                      stop_process_tree "$child_pid" 0.4 2>/dev/null
                      printf finished > {str(cleanup_finished)!r}
                      exit "$status"
                    }}

                    trap 'cleanup $?' EXIT
                    trap 'cleanup 130' INT
                    trap 'cleanup 143' TERM
                    (
                      trap '' INT TERM
                      while true; do sleep 1; done
                    ) &
                    child_pid=$!
                    printf '%s' "$child_pid" > {str(child_pid_file)!r}
                    printf 'READY\\n'
                    while true; do sleep 1; done
                    """
                ),
                encoding="utf-8",
            )

            process = subprocess.Popen(
                ["bash", str(harness)],
                cwd=ROOT,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            child_pid = None
            try:
                self.assertEqual(process.stdout.readline().strip(), "READY")
                child_pid = int(child_pid_file.read_text(encoding="utf-8"))
                os.killpg(process.pid, signal.SIGINT)
                deadline = time.monotonic() + 1
                while time.monotonic() < deadline and not cleanup_started.exists():
                    time.sleep(0.01)
                self.assertTrue(cleanup_started.exists(), "cleanup did not start")
                os.killpg(process.pid, signal.SIGINT)
                stdout, stderr = process.communicate(timeout=3)

                self.assertEqual(process.returncode, 130, stdout + stderr)
                self.assertTrue(cleanup_finished.exists(), "second Ctrl-C aborted cleanup")
                self.assertNotIn("Terminated:", stderr)
                self.assertFalse(process_exists(child_pid), "cleanup left its child running")
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=2)
                if child_pid is not None and process_exists(child_pid):
                    os.kill(child_pid, signal.SIGKILL)


if __name__ == "__main__":
    unittest.main()
