import importlib.util
import json
import pathlib
import subprocess
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "lib" / "ten_minute_m4_dashboard.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ten_minute_m4_dashboard", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TenMinuteM4DashboardTests(unittest.TestCase):
    def test_compact_status_matches_live_shadow_window_format(self):
        dashboard = load_module()

        rendered = dashboard.render_compact_status(
            m4_state(settled=False, include_m3=False), source_state(settled=False), 1_160_000
        )

        self.assertEqual(
            rendered,
            "[窗口] 08:16:40→08:26:40 | 结算倒计时=07:20\n"
            "[状态] live_shadow=RUNNING | RESEARCH ONLY | NO TRADE",
        )
        for verbose_field in ("Brier", "LogLoss", "AUC", "ECE"):
            self.assertNotIn(verbose_field, rendered)

    def test_stale_source_reports_last_update_instead_of_old_window(self):
        dashboard = load_module()

        rendered = dashboard.render_compact_status(
            m4_state(settled=False, include_m3=False),
            source_state(settled=False),
            2_000_000,
        )

        self.assertIn("[窗口] 上游已停更", rendered)
        self.assertIn("最后更新=1970-01-01 08:19:19", rendered)
        self.assertNotIn("08:16:40→08:26:40", rendered)
        self.assertIn("live_shadow=STALE", rendered)

    def test_fresh_heartbeat_with_only_expired_source_event_is_stale(self):
        dashboard = load_module()
        source = source_state(settled=True)
        source["updated_at_ms"] = 1_999_000

        rendered = dashboard.render_compact_status(
            m4_state(settled=True, include_m3=True), source, 2_000_000
        )

        self.assertIn("[窗口] 上游已停更", rendered)
        self.assertNotIn("08:16:40→08:26:40", rendered)
        self.assertIn("live_shadow=STALE", rendered)

    def test_lifecycle_events_show_partial_complete_direction_change_and_settlement(self):
        dashboard = load_module()
        partial = dashboard.lifecycle_events(
            m4_state(settled=False, include_m3=False), source_state(settled=False)
        )

        self.assertEqual(
            partial[0],
            (
                "window:live-event:1000000",
                "[窗口开始] 08:16:40→08:26:40 | M2出数=08:18:40 | M3出数=08:19:40",
            ),
        )
        self.assertEqual(
            partial[1][1], "[M4预测] M2头=UP 55.8% | M3头=WAIT"
        )

        complete = dashboard.lifecycle_events(
            m4_state(settled=True, include_m3=True), source_state(settled=True)
        )
        complete_line = next(
            line for key, line in complete if key.startswith("prediction-complete:")
        )
        self.assertEqual(
            complete_line,
            "[M4预测完成] M2头=UP 55.8% | M3头=DOWN 62.9% | 阶段变化=UP→DOWN",
        )
        self.assertIn(
            (
                "settlement:live-event:1600164",
                "[结果结算] 实际=DOWN | M2头=MISS | M3头=HIT | lag=164ms",
            ),
            complete,
        )

    def test_cli_separates_status_and_events(self):
        with tempfile.TemporaryDirectory() as temp_dir:
            temp = pathlib.Path(temp_dir)
            state_path = temp / "m4.json"
            source_path = temp / "source.json"
            state_path.write_text(
                json.dumps(m4_state(settled=False, include_m3=True)), encoding="utf-8"
            )
            source_path.write_text(json.dumps(source_state(settled=False)), encoding="utf-8")

            status = subprocess.run(
                [
                    "python3",
                    str(MODULE_PATH),
                    "--mode",
                    "status",
                    "--state",
                    str(state_path),
                    "--source-state",
                    str(source_path),
                    "--now-ms",
                    "1160000",
                ],
                check=False,
                capture_output=True,
                text=True,
            )
            events = subprocess.run(
                [
                    "python3",
                    str(MODULE_PATH),
                    "--mode",
                    "events",
                    "--state",
                    str(state_path),
                    "--source-state",
                    str(source_path),
                ],
                check=False,
                capture_output=True,
                text=True,
            )

        self.assertEqual(status.returncode, 0, status.stderr)
        self.assertEqual(status.stdout.count("\n"), 2)
        self.assertEqual(events.returncode, 0, events.stderr)
        self.assertIn("window:live-event:1000000\t[窗口开始]", events.stdout)
        self.assertIn("prediction-complete:live-event:", events.stdout)

    def test_new_source_window_is_visible_before_m2_prediction(self):
        dashboard = load_module()
        source = source_state(settled=True)
        source["updated_at_ms"] = 1_700_000
        source["events"].append(
            {
                "event_cluster_id": "next-event",
                "window_start_ms": 1_600_000,
                "target_settlement_ms": 2_200_000,
                "candidates": {
                    "m2_z_momentum.v2": {"scheduled_observation_ms": 1_720_000},
                    "m3_distance_shadow.v2": {"scheduled_observation_ms": 1_780_000},
                },
                "settlement": None,
            }
        )

        status = dashboard.render_compact_status(
            m4_state(settled=True, include_m3=True), source, 1_700_000
        )
        events = dashboard.lifecycle_events(
            m4_state(settled=True, include_m3=True), source
        )

        self.assertIn("[窗口] 08:26:40→08:36:40 | 结算倒计时=08:20", status)
        self.assertIn(
            (
                "window:next-event:1600000",
                "[窗口开始] 08:26:40→08:36:40 | M2出数=08:28:40 | M3出数=08:29:40",
            ),
            events,
        )


def m4_state(settled: bool, include_m3: bool) -> dict:
    rows = [
        {
            "event_cluster_id": "live-event",
            "phase": "m2",
            "observation_time_ms": 1_119_900,
            "predicted_at_ms": 1_120_500,
            "target_settlement_ms": 1_600_000,
            "up_probability": 0.558,
            "down_probability": 0.442,
            "actual_up": False if settled else None,
        }
    ]
    if include_m3:
        rows.append(
            {
                "event_cluster_id": "live-event",
                "phase": "m3",
                "observation_time_ms": 1_179_900,
                "predicted_at_ms": 1_180_100,
                "target_settlement_ms": 1_600_000,
                "up_probability": 0.371,
                "down_probability": 0.629,
                "actual_up": False if settled else None,
            }
        )
    return {
        "schema_version": "ten-minute-m4-future-oos-state.v1",
        "last_update_ms": 1_159_900,
        "events": rows,
    }


def source_state(settled: bool) -> dict:
    return {
        "updated_at_ms": 1_159_900,
        "events": [
            {
                "event_cluster_id": "live-event",
                "window_start_ms": 1_000_000,
                "target_settlement_ms": 1_600_000,
                "candidates": {
                    "m2_z_momentum.v2": {"scheduled_observation_ms": 1_120_000},
                    "m3_distance_shadow.v2": {"scheduled_observation_ms": 1_180_000},
                },
                "settlement": (
                    {
                        "outcome": "down",
                        "settlement_time_ms": 1_600_164,
                        "lag_ms": 164,
                    }
                    if settled
                    else None
                ),
            }
        ],
    }


if __name__ == "__main__":
    unittest.main()
