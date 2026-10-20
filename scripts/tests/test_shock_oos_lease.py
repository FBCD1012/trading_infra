import os
from pathlib import Path
import signal
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
HELPER = ROOT / "scripts/lib/shock_oos_lease.py"
SHELL = ROOT / "scripts/lib/shock_oos_lease.sh"


class LauncherLease(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory(prefix="oos-lease-")
        self.base = Path(self.tmp.name)
        self.output, self.supervisor = self.base / "output", self.base / "supervisor"
        self.children = []

    def tearDown(self):
        for child in self.children:
            if child.poll() is None:
                os.killpg(child.pid, signal.SIGKILL)
                child.wait()
        self.tmp.cleanup()

    def probe(self, output=None):
        return subprocess.run(["python3", str(HELPER), "check", str(output or self.output),
            str(self.supervisor)],capture_output=True,text=True)

    def test_readonly_probe_does_not_create_directories(self):
        self.assertEqual(self.probe().returncode,0)
        self.assertFalse(self.output.exists())
        self.assertFalse(self.supervisor.exists())

    def test_exact_old_supervisor_is_blocked(self):
        child=subprocess.Popen(["python3","-c","import time; time.sleep(60)",
            "--state-path", str(self.supervisor/"state.json")],start_new_session=True)
        self.children.append(child)
        result=self.probe()
        self.assertEqual(result.returncode,75,result.stderr)
        self.assertIn("旧监督器",result.stderr)

    def test_inherited_lease_shared_by_coordinators_and_released_on_exit(self):
        script='''ROOT_DIR="$1"; source "$2"
shock_oos_acquire_launcher_lease "$3" "$4" || exit $?
# The actual old launcher must accept this inherited lease.
python3 "$ROOT_DIR/scripts/lib/shock_oos_lease.py" check "$3" "$4" || exit $?
bash -c 'source "$1"; shock_oos_acquire_launcher_lease "$2" "$3"' _ "$2" "$3" "$4" || exit $?
printf 'ready\\n'
read -r line
'''
        child=subprocess.Popen(["bash","-c",script,"_",str(ROOT),str(SHELL),
            str(self.output),str(self.supervisor)],stdin=subprocess.PIPE,stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,text=True,start_new_session=True,
            env=dict(os.environ,ROOT_DIR=str(ROOT)))
        self.children.append(child)
        self.assertEqual(child.stdout.readline().strip(),"ready")
        self.assertEqual(self.probe().returncode,75)
        # A different consumer directory still cannot share the supervisor.
        self.assertEqual(self.probe(self.base/"other-output").returncode,75)
        child.communicate("exit\n",timeout=4)
        self.assertEqual(child.returncode,0)
        self.assertEqual(self.probe().returncode,0)


if __name__ == "__main__": unittest.main()
