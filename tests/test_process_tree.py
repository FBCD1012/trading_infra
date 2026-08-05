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
    def test_one_interrupt_uses_one_shared_deadline_and_reaps_every_direct_child(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            temp = Path(temp_dir)
            first_pid_file = temp / "first.pid"
            second_pid_file = temp / "second.pid"
            cleanup_done = temp / "cleanup.done"
            owner = textwrap.dedent(
                f"""
                source {str(PROCESS_TREE_LIB)!r}
                first_pid=""
                second_pid=""
                cleanup_started=0

                cleanup() {{
                  local status="${{1:-130}}"
                  if [[ "$cleanup_started" == "1" ]]; then
                    return
                  fi
                  cleanup_started=1
                  trap - EXIT
                  request_process_stop "$first_pid"
                  request_process_stop "$second_pid"
                  wait_for_processes_stop 0.2 "$first_pid" "$second_pid" || true
                  force_and_reap_process "$first_pid" "first"
                  force_and_reap_process "$second_pid" "second"
                  printf done > {str(cleanup_done)!r}
                  exit "$status"
                }}

                trap 'cleanup 130' INT
                trap 'cleanup 143' TERM
                (
                  trap 'exit 0' TERM
                  while true; do sleep 0.05; done
                ) &
                first_pid=$!
                printf '%s' "$first_pid" > {str(first_pid_file)!r}
                (
                  trap '' TERM
                  while true; do sleep 0.05; done
                ) &
                second_pid=$!
                printf '%s' "$second_pid" > {str(second_pid_file)!r}
                printf 'READY\\n'
                while true; do sleep 0.05; done
                """
            )
            process = subprocess.Popen(
                ["bash", "-c", owner],
                cwd=ROOT,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
                start_new_session=True,
            )
            first_pid = second_pid = None
            try:
                self.assertEqual(process.stdout.readline().strip(), "READY")
                first_pid = int(first_pid_file.read_text(encoding="utf-8"))
                second_pid = int(second_pid_file.read_text(encoding="utf-8"))
                started_at = time.monotonic()
                os.kill(process.pid, signal.SIGINT)
                stdout, stderr = process.communicate(timeout=2)
                elapsed = time.monotonic() - started_at

                self.assertEqual(process.returncode, 130, stdout + stderr)
                self.assertLess(elapsed, 0.8, "one Ctrl-C must use one shared deadline")
                self.assertTrue(cleanup_done.exists())
                self.assertFalse(process_exists(first_pid))
                self.assertFalse(process_exists(second_pid))
                self.assertIn("[强制] second", stderr)
            finally:
                for pid in (first_pid, second_pid):
                    if pid is None:
                        continue
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait(timeout=2)

    def test_direct_children_receive_stop_together_and_are_reaped(self):
        command = textwrap.dedent(
            f"""
            source {str(PROCESS_TREE_LIB)!r}
            slow_child() {{
              trap 'sleep 0.3; exit 0' TERM
              while true; do sleep 0.05; done
            }}
            slow_child &
            first_pid=$!
            slow_child &
            second_pid=$!
            sleep 0.05
            started_at="$(python3 -c 'import time; print(time.monotonic())')"
            request_process_stop "$first_pid"
            request_process_stop "$second_pid"
            finish_process_stop "$first_pid" "first" 1
            finish_process_stop "$second_pid" "second" 1
            python3 -c 'import sys,time; elapsed=time.monotonic()-float(sys.argv[1]); print(elapsed); raise SystemExit(elapsed >= 0.55)' "$started_at"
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

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertLess(float(result.stdout.strip()), 0.55)
        self.assertNotIn("Terminated:", result.stderr)

    def test_forced_direct_child_shutdown_names_the_survivor(self):
        command = textwrap.dedent(
            f"""
            source {str(PROCESS_TREE_LIB)!r}
            (
              trap '' TERM
              while true; do sleep 0.05; done
            ) &
            child_pid=$!
            sleep 0.05
            request_process_stop "$child_pid"
            finish_process_stop "$child_pid" "stubborn-worker" 0.1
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

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("[强制] stubborn-worker", result.stderr)
        self.assertNotIn("Terminated:", result.stderr)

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
                deadline = time.monotonic() + 2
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
