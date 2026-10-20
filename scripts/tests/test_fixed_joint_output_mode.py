"""Real binary validation only: never launches sources or writes sample output."""
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BINARY = Path(os.environ.get("JOINT_COMPACT_BINARY", ROOT / "target/release/fixed_joint_probability_oos"))
ARTIFACT = ROOT / "artifacts/research/v3_full_dynamic_live_20261005_v1/model.json"
CURRENT = {"collection_protocol":"continuous_depth_collection.v2", "wall_candidate_file_sha256":None}


@unittest.skipUnless(BINARY.exists() and ARTIFACT.exists(), "requires frozen bundle and collector")
class OutputModeTests(unittest.TestCase):
    def validate(self, root, output, collection=True):
        command=[str(BINARY),"--artifact",str(ARTIFACT),"--output-dir",str(output),"--validate-only"]
        if collection:
            command.append("--collect-continuous-depth")
        return subprocess.run(command,
            cwd=ROOT,env=dict(os.environ,TRADING_RUNTIME_ROOT=str(root),TRADING_OBSERVABILITY_DIR=str(root/"trace")),
            capture_output=True,text=True,timeout=15)

    def test_preflight_rejects_old_mode_without_touching_evidence(self):
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw); output=root/"oos"; output.mkdir()
            old=dict(CURRENT, collection_protocol="continuous_depth_collection.v1")
            (output/"cli_mode.json").write_text(json.dumps(old))
            (output/"predictions.csv").write_text("existing evidence\n")
            before={p.name:p.read_bytes() for p in output.iterdir()}
            result=self.validate(root,output)
            self.assertNotEqual(result.returncode,0,result.stdout)
            self.assertIn("OOS_MODE_CHANGED_USE_NEW_DIRECTORY",result.stderr)
            self.assertIn(str(output/"cli_mode.json"),result.stderr)
            self.assertIn("continuous_depth_collection.v1",result.stderr)
            self.assertIn("continuous_depth_collection.v2",result.stderr)
            self.assertEqual({p.name:p.read_bytes() for p in output.iterdir()},before)

    def test_dynamic_prediction_mode_keeps_its_identity_separate_from_collection(self):
        for collection_metadata in [False, True]:
            with self.subTest(collection_metadata=collection_metadata), tempfile.TemporaryDirectory() as raw:
                root=Path(raw); output=root/"oos"; output.mkdir()
                saved=CURRENT if collection_metadata else {"wall_candidate_file_sha256":None}
                (output/"cli_mode.json").write_text(json.dumps(saved))
                before={p.name:p.read_bytes() for p in output.iterdir()}
                result=self.validate(root,output,collection=False)
                if collection_metadata:
                    self.assertNotEqual(result.returncode,0,result.stdout)
                    self.assertIn("OOS_MODE_CHANGED_USE_NEW_DIRECTORY",result.stderr)
                else:
                    self.assertEqual(result.returncode,0,result.stderr)
                self.assertEqual({p.name:p.read_bytes() for p in output.iterdir()},before)

    def test_preflight_accepts_matching_and_new_output_without_writing_metadata(self):
        for existing in [True,False]:
            with self.subTest(existing=existing), tempfile.TemporaryDirectory() as raw:
                root=Path(raw); output=root/"oos"
                if existing:
                    output.mkdir(); (output/"cli_mode.json").write_text(json.dumps(CURRENT))
                before={p.name:p.read_bytes() for p in output.iterdir()} if existing else None
                result=self.validate(root,output)
                self.assertEqual(result.returncode,0,result.stderr)
                if existing:
                    self.assertEqual({p.name:p.read_bytes() for p in output.iterdir()},before)
                else:
                    self.assertFalse(output.exists())

    def test_preflight_rejects_corrupt_or_unidentified_existing_ledger(self):
        for case in ["corrupt", "unidentified"]:
            with self.subTest(case=case), tempfile.TemporaryDirectory() as raw:
                root=Path(raw); output=root/"oos"; output.mkdir()
                path=output/("cli_mode.json" if case=="corrupt" else "predictions.csv")
                path.write_text("not valid mode metadata\n")
                before=path.read_bytes()
                result=self.validate(root,output)
                self.assertNotEqual(result.returncode,0,result.stdout)
                self.assertEqual(path.read_bytes(),before)
                self.assertFalse((output/"runtime.lock").exists())

    def test_launcher_stops_before_source_probe_or_session_takeover(self):
        with tempfile.TemporaryDirectory() as raw:
            root=Path(raw); output=root/"explicit_old"; output.mkdir()
            (output/"cli_mode.json").write_text(json.dumps(dict(
                CURRENT, collection_protocol="continuous_depth_collection.v1")))
            (output/"launcher.lock").write_text("existing session evidence\n")
            before={p.name:p.read_bytes() for p in output.iterdir()}
            config=root/"config.yaml"; config.write_text("dry_run: true\n")
            bin_dir=root/"bin"; bin_dir.mkdir()
            # Even if preflight regresses, these fixtures cannot touch an exchange.
            probe=bin_dir/"curl"
            probe.write_text('#!/bin/bash\nprintf "probe\\n" >> "$CASE_ROOT/unexpected_source"\nexit 1\n')
            probe.chmod(0o755)
            env=dict(os.environ, TRADING_RUNTIME_ROOT=str(root), CASE_ROOT=str(root),
                TRADING_OBSERVABILITY_DIR=str(root/"trace"),
                PATH=str(bin_dir)+os.pathsep+os.environ["PATH"])
            result=subprocess.run(["/bin/bash",str(ROOT/"scripts/start_continuous_depth_collection_live.sh"),
                "--artifact",str(ARTIFACT),"--output-dir",str(output),
                "--config",str(config),"--collector-binary",str(BINARY),
                "--liquidity-binary",str(probe),"--gateway-binary",str(probe),
                "--startup-timeout-sec","1"],
                cwd=ROOT, env=env,capture_output=True,text=True,timeout=15)
            self.assertNotEqual(result.returncode,0,result.stdout)
            self.assertIn("OOS_MODE_CHANGED_USE_NEW_DIRECTORY",result.stderr)
            self.assertNotIn("[校验通过]",result.stdout)
            self.assertNotIn("[启动]",result.stdout)
            self.assertFalse((root/"unexpected_source").exists())
            self.assertEqual({p.name:p.read_bytes() for p in output.iterdir()},before)


if __name__ == "__main__":
    unittest.main()
