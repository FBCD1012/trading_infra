"""Real Bash descriptor regression. Fake gateway only; no network or live locks."""
import fcntl
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[2]


class GatewayFdIsolation(unittest.TestCase):
    def test_daemon_cannot_keep_coordinator_lock_via_bash_saved_descriptor(self):
        with tempfile.TemporaryDirectory(prefix="gateway-fds-") as temp:
            root = Path(temp)
            probe = root / "probe.py"
            probe.write_text('''import json, os, time
from pathlib import Path
r=Path(os.environ["CASE_ROOT"])
identity=(r/"lease").stat()
inherited=[]
for name in os.listdir("/dev/fd"):
    try: s=os.fstat(int(name))
    except OSError: continue
    if (s.st_dev,s.st_ino)==(identity.st_dev,identity.st_ino): inherited.append(int(name))
(r/"result.json").write_text(json.dumps({"inherited":inherited,"pid":os.getpid(),"bind":os.environ["BINANCE_REST_GATEWAY_BIND"]}))
while not (r/"stop").exists(): time.sleep(.02)
(r/"stopped").touch()
''')
            binary = root / "fake-gateway"
            binary.write_text('#!/bin/bash\nexec "$TEST_PYTHON" "$CASE_ROOT/probe.py"\n')
            binary.chmod(0o755)
            env = dict(os.environ, CASE_ROOT=str(root), TEST_PYTHON=sys.executable)
            command = '''
exec 9<&"$1"
launch_gateway() {
    /bin/bash "$2" --binary "$3" --bind 127.0.0.1:18789 >"$CASE_ROOT/output" 2>&1 &
    printf '%s' "$!" >"$CASE_ROOT/pid"
}
launch_gateway "$@" 9>&-
'''
            try:
                with (root / "lease").open("a+") as lease:
                    fcntl.flock(lease, fcntl.LOCK_EX | fcntl.LOCK_NB)
                    p = subprocess.run(["/bin/bash", "-c", command, "fixture", str(lease.fileno()),
                                        str(ROOT / "scripts/start_binance_rest_gateway.sh"), str(binary)],
                                       env=env, pass_fds=(lease.fileno(),), capture_output=True, timeout=5)
                    self.assertEqual(p.returncode, 0, p.stderr)
                    deadline = time.monotonic() + 5
                    while not (root / "result.json").exists() and time.monotonic() < deadline:
                        time.sleep(.02)
                    self.assertTrue((root / "result.json").exists(), (root / "output").read_text())
                    result = json.loads((root / "result.json").read_text())
                    self.assertEqual(result["pid"], int((root / "pid").read_text()), "exec must preserve daemon PID")
                    self.assertEqual(result["bind"], "127.0.0.1:18789")
                # The coordinator's original descriptor is now closed. A live
                # daemon must not prevent a subsequent coordinator taking over.
                with (root / "lease").open("r+") as check:
                    try:
                        fcntl.flock(check, fcntl.LOCK_EX | fcntl.LOCK_NB)
                        busy = False
                    except BlockingIOError:
                        busy = True
                self.assertFalse(busy, f"daemon retained coordinator lock on FDs {result['inherited']}")
                self.assertEqual(result["inherited"], [])
            finally:
                (root / "stop").touch()
                deadline = time.monotonic() + 5
                while (root / "result.json").exists() and not (root / "stopped").exists() and time.monotonic() < deadline:
                    time.sleep(.02)


if __name__ == "__main__":
    unittest.main()
