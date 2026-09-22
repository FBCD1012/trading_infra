"""Reuse the same no-network lifecycle contract for the standalone path launcher."""
import importlib.util
from pathlib import Path

spec = importlib.util.spec_from_file_location("joint_launcher_contract", Path(__file__).with_name("test_fixed_joint_probability_live.py"))
contract = importlib.util.module_from_spec(spec)
spec.loader.exec_module(contract)
contract.LAUNCHER = contract.ROOT / "scripts/start_raw_path_model_live.sh"


class RawPathLauncherTests(contract.FixedJointLauncherTests):
    def test_persistence_failure_is_reported_to_trace_before_exit(self):
        source=(contract.ROOT / "crates/trading-research/src/bin/raw_path_live.rs").read_text()
        self.assertIn('"research.persist.failed"',source)
        self.assertIn("HealthState::Unavailable",source)

    def test_incompatible_shared_gateway_is_never_replaced(self):
        with contract.tempfile.TemporaryDirectory() as raw:
            root=Path(raw)
            command,env=self.setup_case(root,reused=True,failing=True)
            curl=root / "bin/curl"
            curl.write_text(curl.read_text().replace('printf \'{"protocol":"binance-rest-gateway-v2"}\'', 'printf \'{"protocol":"obsolete-test-protocol"}\''))
            result=contract.subprocess.run(command,env=env,capture_output=True,text=True,timeout=15)
            self.assertEqual(result.returncode,78,result.stderr)
            self.assertIn("不会替换共享网关",result.stderr)
            self.assertFalse((root / "collector.args").exists())

    def test_cli_binds_hash_and_model_from_one_read_and_uses_process_identity(self):
        source = (contract.ROOT / "crates/trading-research/src/bin/raw_path_live.rs").read_text()
        self.assertIn("load_model_bound(&args.artifact)", source)
        self.assertNotIn("std::fs::read(&args.artifact)", source)
        self.assertNotIn("engine_session()", source)
        self.assertIn('"run_id":run_id', source)

    def test_launcher_never_launches_collector_or_joint_model(self):
        source = contract.LAUNCHER.read_text()
        self.assertNotIn("ten_minute_path_structure_raw_oos", source)
        self.assertNotIn("fixed_joint_probability_oos", source)
        self.assertIn("raw_path_rust_v1_20260917_02/model.json", source)
        self.assertIn("TRADING_OBSERVABILITY_TERMINAL=0", source)


if __name__ == "__main__":
    contract.unittest.main()
