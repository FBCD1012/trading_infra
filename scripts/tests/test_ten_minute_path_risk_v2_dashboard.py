#!/usr/bin/env python3
import importlib.util
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).parents[1] / "lib" / "ten_minute_path_risk_v2_dashboard.py"
SPEC = importlib.util.spec_from_file_location("path_risk_v2_dashboard", MODULE_PATH)
dashboard = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(dashboard)


class PathRiskV2DashboardTest(unittest.TestCase):
    def test_raw_identity_supplies_cutoff_and_rejects_missing_or_wrong_schema(self):
        identity = {"schema_version": "ten_minute_path_risk_v2_future_oos_identity.v2",
                    "oos_start_ms": 1_800_000_600_000}
        state = {"events": []}
        projected = dashboard.with_raw_identity(state, identity)
        self.assertNotIn("oos_start_ms", state)
        self.assertEqual(projected["oos_start_ms"], identity["oos_start_ms"])
        for bad in ({}, dict(identity, schema_version="v1"),
                    dict(identity, oos_start_ms=None), dict(identity, oos_start_ms=123)):
            with self.subTest(identity=bad), self.assertRaises(ValueError):
                dashboard.with_raw_identity(state, bad)

    def test_raw_cutoff_announces_first_complete_window_not_skipped_window(self):
        current = 1_800_000_000_000
        start = current + 600_000
        state = {"events": [], "oos_start_ms": start}
        line = dashboard.heartbeat_event(state, [], now_ms=current + 240_000)[1]
        self.assertIn("[等待首窗]", line)
        self.assertIn(dashboard.format_local_time(start), line)
        self.assertIn("距窗口开始=06:00", line)
        text = "\n".join(v for _, v in dashboard.lifecycle_events(state, {}, [], now_ms=current + 240_000))
        self.assertIn("[窗口预告]", text)
        self.assertNotIn("[窗口开始]", text)
        started = dashboard.heartbeat_event(state, [], now_ms=start + 1000)[1]
        self.assertIn("[窗口]", started)
        self.assertNotIn("[等待首窗]", started)

    def test_raw_only_prediction_and_settlement_use_same_raw_quantiles(self):
        start = 2_000_000_000_000
        events = [settled_event(start, phase, lag_ms=20) for phase in ("m2", "m3")]
        for event in events:
            value = event["prediction"]
            for key in ("raw_upper_bps", "raw_lower_bps", "calibrated_upper_bps", "calibrated_lower_bps"):
                del value[key]
            value.update(
                schema_version="ten_minute_path_risk_v2_live_prediction.v2",
                upper_bps=[4.0, 8.0, 12.0],
                lower_bps=[3.5, 12.0, 15.0],
            )
        text = "\n".join(line for _, line in dashboard.lifecycle_events(
            {"events": events}, {}, [], now_ms=start + 610_000
        ))
        self.assertIn("上冲P50/P80/P95=4.00/8.00/12.00bps", text)
        self.assertIn("下探=3.50/12.00/15.00bps", text)
        self.assertIn("M2预测 上P50/P80/P95=4.00/8.00/12.00bps | 下=3.50/12.00/15.00bps | 结果=P80内", text)
        self.assertIn("M3预测 上P50/P80/P95=4.00/8.00/12.00bps | 下=3.50/12.00/15.00bps | 结果=P80内", text)

    def test_raw_only_missing_fields_never_fall_back_to_calibrated_values(self):
        event = settled_event(2_000_000_000_000, "m2", lag_ms=20)
        event["prediction"]["schema_version"] = "ten_minute_path_risk_v2_live_prediction.v2"
        with self.assertRaises(ValueError):
            dashboard._prediction_line(event)

    def test_unknown_prediction_protocol_is_rejected(self):
        event = settled_event(2_000_000_000_000, "m2", lag_ms=20)
        event["prediction"]["schema_version"] = "unknown"
        with self.assertRaises(ValueError):
            dashboard._prediction_line(event)

    def test_raw_only_rejects_invalid_quantiles(self):
        for values in ([], [1, 2], [1, 3, 2], [-1, 2, 3], [1, 2, float("nan")],
                       [1, 2, float("inf")], [True, 2, 3], ["1", 2, 3]):
            with self.subTest(values=values):
                event = settled_event(2_000_000_000_000, "m2", lag_ms=20)
                event["prediction"].update(
                    schema_version="ten_minute_path_risk_v2_live_prediction.v2",
                    upper_bps=values, lower_bps=[1, 2, 3],
                )
                with self.assertRaises(ValueError):
                    dashboard._prediction_line(event)

    def test_unversioned_incomplete_shape_is_not_treated_as_legacy(self):
        event = settled_event(2_000_000_000_000, "m2", lag_ms=20)
        del event["prediction"]["raw_upper_bps"]
        with self.assertRaises(ValueError):
            dashboard._prediction_line(event)

    def test_empty_state_shows_aligned_window_and_phase_schedule(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        now_ms = window_start + 350_000

        line = dashboard.heartbeat_event({}, [], now_ms=now_ms)[1]

        self.assertIn(
            f"[窗口] {dashboard.format_local_time(window_start)}→"
            f"{dashboard.format_local_time(window_start + 600_000)}",
            line,
        )
        self.assertIn("M2出数=", line)
        self.assertIn("M3出数=", line)
        self.assertIn("结算倒计时=04:10", line)

    def test_rejected_phase_is_emitted_once_with_reason(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        features = [
            feature(window_start, "m2", "rejected", ["missing_m0_remaining_volatility"]),
            feature(window_start, "m3", "accepted", []),
        ]

        records = dashboard.lifecycle_events({}, {}, features, now_ms=window_start + 190_000)
        text = "\n".join(line for _, line in records)

        self.assertIn("[路径预测 M2] 不可评估(missing_m0_remaining_volatility)", text)
        self.assertNotIn("[路径预测 M3] 不可评估", text)

    def test_prediction_and_settlement_use_calibrated_path_quantiles(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        state = {
            "events": [
                settled_event(window_start, "m2", lag_ms=20),
                settled_event(window_start, "m3", lag_ms=31),
            ]
        }

        records = dashboard.lifecycle_events(state, {}, [], now_ms=window_start + 610_000)
        text = "\n".join(line for _, line in records)

        self.assertIn("[路径预测 M2] 波动=LOW | 尺度=14.20bps", text)
        self.assertIn("上冲P50/P80/P95=4.20/8.40/13.00bps", text)
        self.assertIn("下探=3.80/7.90/12.50bps", text)
        self.assertEqual(text.count("[路径结算对比]"), 1)
        self.assertIn("实际上冲/下探=8.00/11.00bps", text)
        self.assertIn(
            "M2预测 上P50/P80/P95=4.20/8.40/13.00bps | "
            "下=3.80/7.90/12.50bps | 结果=突破P80(下)",
            text,
        )
        self.assertIn(
            "M3预测 上P50/P80/P95=4.20/8.40/13.00bps | "
            "下=3.80/7.90/12.50bps | 结果=突破P80(下)",
            text,
        )
        self.assertIn("结算延迟 M2=20ms · M3=31ms", text)

    def test_settlement_comparison_waits_for_both_phases(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        state = {"events": [settled_event(window_start, "m2", lag_ms=20)]}

        records = dashboard.lifecycle_events(state, {}, [], now_ms=window_start + 610_000)
        text = "\n".join(line for _, line in records)

        self.assertNotIn("[路径结算对比]", text)
        self.assertNotIn("[路径覆盖结算 M2]", text)

    def test_report_progress_only_changes_when_statistics_change(self):
        report = {
            "prediction_rows": 12,
            "complete_rows": 10,
            "complete_windows": 5,
            "release_ready": False,
            "blockers": ["complete_windows_below_1000"],
        }

        first = dashboard.report_event(report)
        second = dashboard.report_event(dict(report))

        self.assertEqual(first, second)
        self.assertIn("完整窗口=5/1000", first[1])
        self.assertIn("发布门禁=未通过", first[1])

    def test_cursor_deduplicates_lifecycle_but_allows_next_minute_heartbeat(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        state = {"events": []}
        first = [dashboard.heartbeat_event(state, [], now_ms=window_start + 10_000)]
        seen = {first[0][0]}

        same_minute = dashboard.unseen_events(
            [dashboard.heartbeat_event(state, [], now_ms=window_start + 40_000)], seen
        )
        next_minute = dashboard.unseen_events(
            [dashboard.heartbeat_event(state, [], now_ms=window_start + 70_000)], seen
        )

        self.assertEqual(same_minute, [])
        self.assertEqual(len(next_minute), 1)

    def test_existing_phase_settlement_cursor_suppresses_historical_merged_replay(self):
        window_start = 2_000_000_200_000 - (2_000_000_200_000 % 600_000)
        m2_settlement_ms = window_start + 600_020
        m3_settlement_ms = window_start + 600_031
        records = [
            (
                f"settlement-comparison:{window_start}:"
                f"{m2_settlement_ms}:{m3_settlement_ms}",
                "[路径结算对比] historical",
            )
        ]
        seen = {
            f"settlement:path-v2:{window_start}:m2:{m2_settlement_ms}",
            f"settlement:path-v2:{window_start}:m3:{m3_settlement_ms}",
        }

        self.assertEqual(dashboard.unseen_events(records, seen), [])


def feature(window_start: int, phase: str, quality: str, blockers: list[str]) -> dict:
    elapsed = 120_000 if phase == "m2" else 180_000
    return {
        "record_id": f"path-v2:{window_start}:{phase}",
        "window_start_ms": window_start,
        "phase": phase,
        "scheduled_observation_ms": window_start + elapsed,
        "target_settlement_ms": window_start + 600_000,
        "quality_status": quality,
        "blockers": blockers,
    }


def prediction(window_start: int, phase: str) -> dict:
    elapsed = 120_000 if phase == "m2" else 180_000
    return {
        "event_cluster_id": f"path-v2:{window_start}:{phase}",
        "phase": phase,
        "window_start_ms": window_start,
        "observation_time_ms": window_start + elapsed,
        "target_settlement_ms": window_start + 600_000,
        "predicted_scale_bps": 14.2,
        "regime": "low",
        "raw_upper_bps": [4.0, 8.0, 12.0],
        "raw_lower_bps": [3.5, 7.5, 12.0],
        "calibrated_upper_bps": [4.2, 8.4, 13.0],
        "calibrated_lower_bps": [3.8, 7.9, 12.5],
        "actionable": False,
    }


def settled_event(window_start: int, phase: str, lag_ms: int) -> dict:
    elapsed = 120_000 if phase == "m2" else 180_000
    return {
        "record_id": f"path-v2:{window_start}:{phase}",
        "predicted_at_ms": window_start + elapsed + 100,
        "prediction": prediction(window_start, phase),
        "settlement": {
            "settlement_time_ms": window_start + 600_000 + lag_ms,
            "settlement_lag_ms": lag_ms,
            "max_up_bps": 8.0,
            "max_down_bps": 11.0,
        },
        "actionable": False,
    }


if __name__ == "__main__":
    unittest.main()
