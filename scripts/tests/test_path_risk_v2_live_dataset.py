import importlib.util
import json
import pathlib
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "lib" / "path_risk_v2_live_dataset.py"


def load_module():
    if not MODULE_PATH.exists():
        raise AssertionError(f"live dataset module is missing: {MODULE_PATH}")
    spec = importlib.util.spec_from_file_location("path_risk_v2_live_dataset", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class PathRiskV2LiveDatasetTests(unittest.TestCase):
    def test_builds_one_row_per_complete_window_and_splits_by_time(self):
        module = load_module()
        with tempfile.TemporaryDirectory() as raw:
            root = pathlib.Path(raw)
            features = root / "features.csv"
            settlements = root / "settlements.csv"
            self._write_sources(features, settlements, windows=10)

            dataset, manifest = module.build_dataset(
                features, settlements, oos_start_ms=600_000
            )

            self.assertEqual(len(dataset), 9)
            self.assertEqual([row["split"] for row in dataset], ["train"] * 5 + ["calibration"] * 2 + ["test"] * 2)
            self.assertEqual(set(dataset[0]["phases"]), {"m2", "m3"})
            self.assertEqual(dataset[0]["phases"]["m2"]["labels"]["max_up_bps"], 11.0)
            self.assertEqual(manifest["independent_windows"], 9)
            self.assertEqual(manifest["split_windows"], {"train": 5, "calibration": 2, "test": 2})
            self.assertFalse(manifest["includes_t0_direction_label"])

    def test_rejects_phase_identity_mismatch_instead_of_silently_joining(self):
        module = load_module()
        with tempfile.TemporaryDirectory() as raw:
            root = pathlib.Path(raw)
            features = root / "features.csv"
            settlements = root / "settlements.csv"
            self._write_sources(features, settlements, windows=2)
            text = settlements.read_text().replace(
                "path-v2:0:m2,path_risk_v2_settlement_tape.v1,0,m2,120000",
                "path-v2:0:m2,path_risk_v2_settlement_tape.v1,0,m2,119000",
            )
            settlements.write_text(text)

            with self.assertRaisesRegex(ValueError, "observation identity mismatch"):
                module.build_dataset(features, settlements, oos_start_ms=0)

    @staticmethod
    def _write_sources(features, settlements, windows):
        feature_header = "record_id,schema_version,window_start_ms,phase,scheduled_observation_ms,target_settlement_ms,m0_remaining_volatility_bps,quality_status,blockers_json,features_json,actionable\n"
        settlement_header = "record_id,schema_version,window_start_ms,phase,observation_time_ms,target_settlement_ms,settlement_time_ms,settlement_lag_ms,settlement_price,settlement_timely,quality_status,blockers_json,max_up_bps,max_down_bps,max_up_offset_ms,max_down_offset_ms,future_path_variation_json,actionable\n"
        feature_rows = []
        settlement_rows = []
        for index in range(windows):
            start = index * 600_000
            target = start + 600_000
            for phase, elapsed in (("m2", 120_000), ("m3", 180_000)):
                observation = start + elapsed
                feature = {
                    "schema_version": "path_risk_v2_observation_features.v1",
                    "observation_time_ms": observation,
                    "current_price": 100.0 + index,
                    "price_change_bps": {"10": 1.0},
                    "variation_by_horizon_secs": {},
                    "volatility_of_volatility": 0.1,
                    "trade_arrival_intensity_180s": 2.0,
                    "aggressive_trade_imbalance_180s": 0.2,
                    "high_low_range_180s_bps": 3.0,
                    "source_first_trade_id": index * 10 + 1,
                    "source_last_trade_id": index * 10 + 2,
                    "source_trade_count": 2,
                    "source_coverage_start_ms": observation - 180_000,
                    "source_coverage_end_ms": observation,
                    "actionable": False,
                }
                record_id = f"path-v2:{start}:{phase}"
                feature_rows.append(
                    [record_id, "path_risk_v2_feature_tape.v1", start, phase, observation, target, 20.0, "accepted", "[]", json.dumps(feature, separators=(",", ":")), "false"]
                )
                variation = {"realized_variance": 0.01, "trade_count": 3}
                settlement_rows.append(
                    [record_id, "path_risk_v2_settlement_tape.v1", start, phase, observation, target, target + 50, 50, 101.0, "true", "accepted", "[]", 10.0 + index, 5.0, 1000, 2000, json.dumps(variation, separators=(",", ":")), "false"]
                )
        import csv
        with features.open("w", newline="") as handle:
            handle.write(feature_header)
            csv.writer(handle).writerows(feature_rows)
        with settlements.open("w", newline="") as handle:
            handle.write(settlement_header)
            csv.writer(handle).writerows(settlement_rows)


if __name__ == "__main__":
    unittest.main()
