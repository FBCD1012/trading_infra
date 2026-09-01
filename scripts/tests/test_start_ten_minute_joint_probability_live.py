#!/usr/bin/env python3
import os
import subprocess
import tempfile
import unittest
from pathlib import Path


ROOT = Path(__file__).parents[2]
LAUNCHER = ROOT / "scripts" / "start_ten_minute_joint_probability_live.sh"


class JointProbabilityOnlyLiveLauncherTest(unittest.TestCase):
    def test_restarts_reused_upstream_when_owner_exits_during_handoff(self):
        with tempfile.TemporaryDirectory() as raw:
            temp = Path(raw)
            joint_dir = temp / "joint"
            output_dir = temp / "oos"
            joint_dir.mkdir()
            output_dir.mkdir()
            (joint_dir / "joint_shadow_state_v1.json").write_text("{}")
            artifact = temp / "artifact.json"
            artifact.write_text("{}")

            old_owner = subprocess.Popen(["bash", "-c", "sleep 0.3"])
            self.addCleanup(lambda: old_owner.poll() is None and old_owner.terminate())
            (joint_dir / "joint_shadow_runtime_v1.lock").write_text(
                f"{old_owner.pid}\n"
            )

            replacement_started = temp / "replacement-started"
            replacement = temp / "replacement-upstream.sh"
            replacement.write_text(
                "#!/usr/bin/env bash\n"
                "trap 'exit 0' TERM INT\n"
                f"touch {replacement_started}\n"
                f"printf '{{}}\\n' > {joint_dir / 'joint_shadow_state_v1.json'}\n"
                f"printf '%s\\n' \"$$\" > {joint_dir / 'joint_shadow_runtime_v1.lock'}\n"
                "while true; do sleep 1; done\n"
            )
            replacement.chmod(0o755)

            oos = temp / "oos.sh"
            oos.write_text(
                "#!/usr/bin/env bash\n"
                "sleep 2\n"
                "printf '[联合预测] UP 55.0%%\\n'\n"
            )
            oos.chmod(0o755)

            result = subprocess.run(
                [
                    "bash", str(LAUNCHER),
                    "--joint-live-launcher", str(replacement),
                    "--oos-launcher", str(oos),
                    "--artifact", str(artifact),
                    "--joint-shadow-dir", str(joint_dir),
                    "--output-dir", str(output_dir),
                    "--upstream-log", str(temp / "upstream.log"),
                    "--startup-timeout-sec", "5",
                    "--freshness-sec", "5",
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                env={**os.environ, "TRADING_RUNTIME_ROOT": str(temp)},
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(
                replacement_started.exists(),
                "launcher did not replace the upstream lost during handoff",
            )
            self.assertIn("[联合预测] UP 55.0%", result.stdout)

    def test_stops_verified_previous_oos_owner_before_starting_replacement(self):
        with tempfile.TemporaryDirectory() as raw:
            temp = Path(raw)
            joint_dir = temp / "joint"
            output_dir = temp / "oos"
            joint_dir.mkdir()
            output_dir.mkdir()
            (joint_dir / "joint_shadow_state_v1.json").write_text("{}")
            artifact = temp / "artifact.json"
            artifact.write_text("{}")

            upstream = temp / "upstream.sh"
            upstream.write_text(
                "#!/usr/bin/env bash\n"
                "trap 'exit 0' TERM INT\n"
                f"printf '%s\\n' \"$$\" > {joint_dir / 'joint_shadow_runtime_v1.lock'}\n"
                "while true; do sleep 1; done\n"
            )
            upstream.chmod(0o755)

            old_oos = temp / "ten_minute_joint_probability_oos_old.sh"
            old_oos.write_text("#!/usr/bin/env bash\ntrap 'exit 0' TERM INT\nwhile true; do sleep 1; done\n")
            old_oos.chmod(0o755)
            old_owner = subprocess.Popen(["bash", str(old_oos)])
            self.addCleanup(lambda: old_owner.poll() is None and old_owner.terminate())
            (output_dir / "joint_probability_oos_runtime_v1.lock").write_text(
                f"{old_owner.pid}\n"
            )

            replacement = temp / "replacement_oos.sh"
            replacement.write_text("#!/usr/bin/env bash\nprintf '[联合预测] DOWN 60.0%%\\n'\n")
            replacement.chmod(0o755)

            result = subprocess.run(
                [
                    "bash", str(LAUNCHER),
                    "--joint-live-launcher", str(upstream),
                    "--oos-launcher", str(replacement),
                    "--artifact", str(artifact),
                    "--joint-shadow-dir", str(joint_dir),
                    "--output-dir", str(output_dir),
                    "--upstream-log", str(temp / "upstream.log"),
                    "--startup-timeout-sec", "5",
                    "--freshness-sec", "5",
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                env={**os.environ, "TRADING_RUNTIME_ROOT": str(temp)},
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            old_owner.wait(timeout=2)
            self.assertIn("[接管] 已停止旧联合概率 OOS", result.stdout)
            self.assertIn("[联合预测] DOWN 60.0%", result.stdout)

    def test_fresh_orphan_state_does_not_fake_a_running_upstream(self):
        with tempfile.TemporaryDirectory() as raw:
            temp = Path(raw)
            joint_dir = temp / "joint"
            joint_dir.mkdir()
            (joint_dir / "joint_shadow_state_v1.json").write_text("{}")
            artifact = temp / "artifact.json"
            artifact.write_text("{}")
            started = temp / "upstream-started"
            upstream = temp / "upstream.sh"
            upstream.write_text(
                "#!/usr/bin/env bash\n"
                "trap 'exit 0' TERM INT\n"
                f"touch {started}\n"
                f"printf '%s\\n' \"$$\" > {joint_dir / 'joint_shadow_runtime_v1.lock'}\n"
                "while true; do sleep 1; done\n"
            )
            upstream.chmod(0o755)
            oos = temp / "oos.sh"
            oos.write_text("#!/usr/bin/env bash\nprintf '[联合预测] UP 55.0%%\\n'\n")
            oos.chmod(0o755)

            result = subprocess.run(
                [
                    "bash", str(LAUNCHER),
                    "--joint-live-launcher", str(upstream),
                    "--oos-launcher", str(oos),
                    "--artifact", str(artifact),
                    "--joint-shadow-dir", str(joint_dir),
                    "--output-dir", str(temp / "oos"),
                    "--upstream-log", str(temp / "upstream.log"),
                    "--startup-timeout-sec", "5",
                    "--freshness-sec", "5",
                ],
                cwd=ROOT,
                text=True,
                capture_output=True,
                env={**os.environ, "TRADING_RUNTIME_ROOT": str(temp)},
            )

            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(started.exists(), "orphan state incorrectly reused as a live producer")

    def test_hides_upstream_output_and_cleans_owned_process(self):
        with tempfile.TemporaryDirectory() as raw:
            temp = Path(raw)
            joint_dir = temp / "joint"
            output_dir = temp / "oos"
            joint_dir.mkdir()
            artifact = temp / "artifact.json"
            artifact.write_text("{}")
            upstream_pid = temp / "upstream.pid"
            upstream = temp / "upstream.sh"
            upstream.write_text(
                "#!/usr/bin/env bash\n"
                "set -euo pipefail\n"
                "trap 'exit 0' TERM INT\n"
                f"printf '%s\\n' \"$$\" > {upstream_pid}\n"
                "printf 'UPSTREAM NOISE\\n'\n"
                f"printf '{{}}\\n' > {joint_dir / 'joint_shadow_state_v1.json'}\n"
                f"printf '%s\\n' \"$$\" > {joint_dir / 'joint_shadow_runtime_v1.lock'}\n"
                "while true; do sleep 1; done\n"
            )
            upstream.chmod(0o755)
            oos = temp / "oos.sh"
            oos.write_text(
                "#!/usr/bin/env bash\n"
                "printf '[窗口] 09:00:00→09:10:00 | 结算倒计时=06:00\\n'\n"
                "printf '[联合预测] UP 63.8%% | RESEARCH ONLY\\n'\n"
                "printf '[累计质量] 预测=1 · 已结算=0 · 待结算=1\\n'\n"
            )
            oos.chmod(0o755)
            upstream_log = temp / "upstream.log"

            result = subprocess.run(
                [
                    "bash", str(LAUNCHER),
                    "--joint-live-launcher", str(upstream),
                    "--oos-launcher", str(oos),
                    "--artifact", str(artifact),
                    "--joint-shadow-dir", str(joint_dir),
                    "--output-dir", str(output_dir),
                    "--upstream-log", str(upstream_log),
                    "--startup-timeout-sec", "5",
                    "--freshness-sec", "5",
                ],
                cwd=ROOT,
                check=False,
                text=True,
                capture_output=True,
                env={**os.environ, "TRADING_RUNTIME_ROOT": str(temp)},
            )

            self.assertEqual(
                result.returncode,
                0,
                result.stderr + "\n" + (upstream_log.read_text() if upstream_log.exists() else "no log"),
            )
            self.assertIn("[联合预测] UP 63.8%", result.stdout)
            self.assertNotIn("UPSTREAM NOISE", result.stdout)
            self.assertIn("UPSTREAM NOISE", upstream_log.read_text())
            pid = upstream_pid.read_text().strip()
            try:
                os.kill(int(pid), 0)
                alive = True
            except ProcessLookupError:
                alive = False
            self.assertFalse(alive, "owned upstream was not stopped")

    def test_help_promises_probability_only_display(self):
        result = subprocess.run(
            ["bash", str(LAUNCHER), "--help"],
            cwd=ROOT,
            check=True,
            text=True,
            capture_output=True,
        )
        self.assertIn("只显示联合概率", result.stdout)
        self.assertIn("--joint-live-launcher", result.stdout)
        self.assertIn("--oos-launcher", result.stdout)

    def test_uses_joint_shadow_runtime_lock_not_per_update_lock(self):
        source = LAUNCHER.read_text()
        self.assertIn("joint_shadow_runtime_v1.lock", source)
        self.assertNotIn('STATE_LOCK="$JOINT_DIR/joint_shadow_state_v1.lock"', source)

    def test_reports_joint_state_warmup_while_upstream_is_initializing(self):
        source = LAUNCHER.read_text()
        self.assertIn("[预热] 联合上游构建中", source)
        self.assertIn("upstream_status_label", source)


if __name__ == "__main__":
    unittest.main()
