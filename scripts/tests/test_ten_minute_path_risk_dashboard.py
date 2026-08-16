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
    def test_emits_combined_settlement_after_a_newer_window_exists(self):
        state = {
            "events": [
                {
                    "window_id": "old",
                    "window_start_ms": 1_999_999_400_000,
                    "target_settlement_ms": 2_000_000_000_000,
                    "phases": {
                        "seconds120": phase(120, settled=True),
                        "seconds180": phase(180, settled=True),
                    },
                },
                {
                    "window_id": "current",
                    "window_start_ms": 2_000_000_000_000,
                    "target_settlement_ms": 2_000_000_600_000,
                    "phases": {
                        "seconds120": phase(120, settled=False),
                        "seconds180": phase(180, settled=False),
                    },
                },
            ]
        }

        records = dashboard.lifecycle_events(state)
        text = "\n".join(line for _, line in records)
        self.assertEqual(len(records), 7)
        self.assertEqual(text.count("[窗口开始]"), 2)
        self.assertIn("[路径预测 120秒]", text)
        self.assertIn("[路径预测 180秒]", text)
        self.assertIn("[路径覆盖结算]", text)
        self.assertIn("120秒=P80内 | 实际上/下=8.00/5.00bps", text)
        self.assertIn("分档=P80内/P80内", text)
        self.assertEqual(text.count("[路径覆盖结算]"), 1)
        self.assertNotIn("HIT", text)
        self.assertNotIn("MISS", text)
        self.assertNotIn("P(UP)", text)
        self.assertNotIn("P(DOWN)", text)
        self.assertNotIn("多数", text)
        self.assertNotIn("首次显著路径", text)
        self.assertNotIn("上/下/未触及", text)
        prediction = next(line for _, line in records if line.startswith("[路径预测 120秒]"))
        self.assertIn("中位到达", prediction)
        self.assertNotIn("ms", prediction)

    def test_combined_settlement_names_not_evaluable_phase(self):
        state = {
            "events": [{
                "window_id": "mixed",
                "window_start_ms": 2_000_000_000_000,
                "target_settlement_ms": 2_000_000_600_000,
                "phases": {
                    "seconds120": phase(120, settled=True),
                    "seconds180": not_evaluable_phase(180),
                },
            }]
        }

        text = "\n".join(line for _, line in dashboard.lifecycle_events(state))
        self.assertIn("[路径覆盖结算]", text)
        self.assertIn("120秒=P80内 | 实际上/下=8.00/5.00bps", text)
        self.assertIn("180秒=不可评估(snapshot_not_high_quality)", text)

    def test_p80_path_envelope_names_upper_breach(self):
        breached = phase(120, settled=True)
        breached["settlement"]["max_up_bps"] = 9.0
        state = {
            "events": [{
                "window_id": "upper-breach",
                "window_start_ms": 2_000_000_000_000,
                "target_settlement_ms": 2_000_000_600_000,
                "phases": {
                    "seconds120": breached,
                    "seconds180": phase(180, settled=True),
                },
            }]
        }

        text = "\n".join(line for _, line in dashboard.lifecycle_events(state))
        self.assertIn("120秒=突破P80(上) | 实际上/下=9.00/5.00bps", text)
        self.assertIn("分档=P95内/P80内", text)
        self.assertIn("180秒=P80内", text)
        self.assertNotIn("HIT", text)
        self.assertNotIn("MISS", text)

    def test_p80_path_envelope_names_lower_and_both_side_breaches(self):
        lower = phase(120, settled=True)
        lower["settlement"]["max_down_bps"] = 8.0
        both = phase(180, settled=True)
        both["settlement"]["max_up_bps"] = 9.0
        both["settlement"]["max_down_bps"] = 8.0
        state = {
            "events": [{
                "window_id": "lower-and-both-breach",
                "window_start_ms": 2_000_000_000_000,
                "target_settlement_ms": 2_000_000_600_000,
                "phases": {
                    "seconds120": lower,
                    "seconds180": both,
                },
            }]
        }

        text = "\n".join(line for _, line in dashboard.lifecycle_events(state))
        self.assertIn("120秒=突破P80(下)", text)
        self.assertIn("180秒=突破P80(上/下)", text)
        self.assertNotIn("HIT", text)
        self.assertNotIn("MISS", text)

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

    def test_heartbeat_reports_current_window_once_per_minute(self):
        window_start = 2_000_000_000_000
        now_ms = window_start + 530_000
        state = {
            "events": [{
                "window_id": "current",
                "window_start_ms": window_start,
                "target_settlement_ms": window_start + 600_000,
                "phases": {},
            }]
        }

        first_key, line = dashboard.heartbeat_event(state, now_ms=now_ms)
        same_key, _ = dashboard.heartbeat_event(state, now_ms=now_ms + 20_000)
        next_key, _ = dashboard.heartbeat_event(state, now_ms=now_ms + 60_000)

        self.assertEqual(first_key, f"heartbeat:current:{now_ms // 60_000}")
        self.assertEqual(first_key, same_key)
        self.assertNotEqual(first_key, next_key)
        self.assertIn("[窗口]", line)
        self.assertIn("结算倒计时=01:10", line)

    def test_v1_cursor_migration_seeds_history_without_replay(self):
        records = [
            ("window:old:100", "old window"),
            ("settlement:old", "old settlement"),
            ("window:current:700", "current window"),
            ("prediction:current:seconds120:820", "current prediction"),
            ("heartbeat:current:20", "current heartbeat"),
        ]
        cursor = {
            "schema_version": "path-risk-dashboard-cursor.v1",
            "seen": ["window:current:700", "prediction:current:seconds120:820"],
        }

        fresh, seen = dashboard.select_fresh_records(records, cursor, "current")

        self.assertEqual(fresh, [("heartbeat:current:20", "current heartbeat")])
        self.assertEqual(seen, {key for key, _ in records})

        new_records = records + [("settlement:current", "new settlement")]
        v2_cursor = {
            "schema_version": dashboard.CURSOR_SCHEMA_VERSION,
            "seen": sorted(seen),
        }
        fresh, seen = dashboard.select_fresh_records(new_records, v2_cursor, "current")
        self.assertEqual(fresh, [("settlement:current", "new settlement")])
        self.assertIn("settlement:current", seen)

    def test_empty_cursor_emits_only_latest_window_lifecycle(self):
        records = [
            ("window:old:100", "old window"),
            ("settlement:old", "old settlement"),
            ("window:current:700", "current window"),
            ("prediction:current:seconds120:820", "current prediction"),
            ("heartbeat:current:20", "current heartbeat"),
        ]

        fresh, seen = dashboard.select_fresh_records(records, {}, "current")

        self.assertEqual(
            fresh,
            [
                ("window:current:700", "current window"),
                ("prediction:current:seconds120:820", "current prediction"),
                ("heartbeat:current:20", "current heartbeat"),
            ],
        )
        self.assertEqual(seen, {key for key, _ in records})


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


def not_evaluable_phase(seconds: int) -> dict:
    return {
        "phase": f"seconds{seconds}",
        "lifecycle": "not_evaluable",
        "scheduled_observation_ms": 2_000_000_000_000 + seconds * 1000,
        "prediction": None,
        "settlement": None,
        "reason": "snapshot_not_high_quality",
    }


if __name__ == "__main__":
    unittest.main()
