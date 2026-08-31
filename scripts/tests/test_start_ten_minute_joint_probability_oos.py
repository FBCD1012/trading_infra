#!/usr/bin/env python3
import os
import subprocess
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).parents[2]
LAUNCHER = ROOT / "scripts" / "start_ten_minute_joint_probability_oos.sh"


class JointProbabilityOosLauncherTest(unittest.TestCase):
    def test_starts_only_requested_oos_binary(self):
        with tempfile.TemporaryDirectory() as raw:
            temp = Path(raw)
            binary = temp / "fake-oos"
            binary.write_text("#!/usr/bin/env bash\nprintf 'ARGS:%s\\n' \"$*\"\n")
            binary.chmod(0o755)
            artifact = temp / "artifact.json"
            artifact.write_text("{}")
            joint = temp / "joint"
            joint.mkdir()
            (joint / "joint_shadow_state_v1.json").write_text("{}")
            output = temp / "output"

            result = subprocess.run(
                [
                    "bash", str(LAUNCHER),
                    "--binary", str(binary),
                    "--artifact", str(artifact),
                    "--joint-shadow-dir", str(joint),
                    "--output-dir", str(output),
                    "--interval-sec", "7",
                    "--once",
                ],
                cwd=ROOT,
                check=True,
                text=True,
                capture_output=True,
                env={**os.environ, "TRADING_RUNTIME_ROOT": str(temp)},
            )

            self.assertIn(f"--artifact {artifact}", result.stdout)
            self.assertIn(f"--joint-shadow-dir {joint}", result.stdout)
            self.assertIn(f"--output-dir {output}", result.stdout)
            self.assertIn("--interval-sec 7 --once", result.stdout)
            self.assertNotIn("liquidity", result.stdout.lower())
            self.assertNotIn("path-risk-dir", result.stdout)


if __name__ == "__main__":
    unittest.main()
