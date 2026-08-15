#!/usr/bin/env python3
import importlib.util
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).parents[1] / "lib" / "ten_minute_path_risk_dashboard.py"
SPEC = importlib.util.spec_from_file_location("path_risk_dashboard", MODULE_PATH)
dashboard = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(dashboard)


class PathRiskDashboardTest(unittest.TestCase):
    def test_emits_only_separate_lifecycle_events_for_latest_window(self):
        state = {
            "events": [
                {"window_id": "old", "window_start_ms": 100, "target_settlement_ms": 700, "phases": {}},
                {
                    "window_id": "current",
                    "window_start_ms": 2_000_000_000_000,
                    "target_settlement_ms": 2_000_000_600_000,
                    "phases": {
                        "seconds120": phase(120, settled=True),
                        "seconds180": phase(180, settled=False),
                    },
                },
            ]
        }

        records = dashboard.lifecycle_events(state)
        text = "\n".join(line for _, line in records)
        self.assertEqual(len(records), 4)
        self.assertIn("[窗口开始]", text)
        self.assertIn("[路径预测 120秒]", text)
        self.assertIn("[路径预测 180秒]", text)
        self.assertIn("[路径结算 120秒]", text)
        self.assertNotIn("old", text)
        self.assertNotIn("P(UP)", text)
        self.assertNotIn("P(DOWN)", text)
        self.assertNotIn("多数", text)
        self.assertNotIn("首次显著路径", text)
        self.assertNotIn("上/下/未触及", text)
        prediction = next(line for _, line in records if line.startswith("[路径预测 120秒]"))
        self.assertIn("中位到达", prediction)
        self.assertNotIn("ms", prediction)

    def test_cursor_filters_events_after_restart(self):
        state = {
            "events": [{
                "window_id": "current",
                "window_start_ms": 2_000_000_000_000,
                "target_settlement_ms": 2_000_000_600_000,
                "phases": {"seconds120": phase(120, settled=False)},
            }]
        }
        records = dashboard.lifecycle_events(state)
        seen = {key for key, _ in records}
        self.assertEqual(dashboard.unseen_events(records, seen), [])


def phase(seconds: int, settled: bool) -> dict:
    distribution = {
        "upper_excursion": {"p50": 4.2, "p80": 8.4, "p95": 13.0},
        "lower_excursion": {"p50": 3.8, "p80": 7.9, "p95": 12.5},
        "upper_time": {"p50": 80_000, "p80": 160_000, "p95": 250_000},
        "lower_time": {"p50": 90_000, "p80": 170_000, "p95": 260_000},
        "first_upper_probability": 0.4,
        "first_lower_probability": 0.35,
        "neither_probability": 0.25,
        "material_move_bps": 4.0,
    }
    value = {
        "phase": f"seconds{seconds}",
        "lifecycle": "settled" if settled else "predicted",
        "scheduled_observation_ms": 2_000_000_000_000 + seconds * 1000,
        "prediction": {
            "predicted_at_ms": 2_000_000_000_000 + seconds * 1000 + 100,
            "distribution": distribution,
        },
        "settlement": None,
    }
    if settled:
        value["settlement"] = {
            "max_up_bps": 8.0,
            "max_down_bps": 5.0,
            "max_up_offset_ms": 70_000,
            "max_down_offset_ms": 140_000,
            "first_material_side": "upper",
        }
    return value


if __name__ == "__main__":
    unittest.main()
