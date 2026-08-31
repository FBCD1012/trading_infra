import importlib.util
import json
import pathlib
import subprocess
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "lib" / "ten_minute_m2_dashboard.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ten_minute_m2_dashboard", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TenMinuteM2DashboardTests(unittest.TestCase):
    def test_selected_candidate_generation_omits_retired_momentum_everywhere(self):
        dashboard = load_module()
        state = live_state(settled=True)
        del state["events"][0]["candidates"]["m2_z_momentum.v2"]
        selected_report = report()
        del selected_report["candidates"]["m2_z_momentum.v2"]

        lifecycle = dashboard.lifecycle_events(state)
        complete_line = next(
            line for key, line in lifecycle if key.startswith("prediction-complete:")
        )
        settlement_line = next(
            line for key, line in lifecycle if key.startswith("settlement:")
        )
        rendered = dashboard.render_dashboard(state, selected_report, 1_601_289)

        self.assertEqual(
            complete_line,
            "[预测完成] M2-Z=UP 62.1% | M3=UP 70.0% | 多数=UP 2:0",
        )
        self.assertEqual(
            settlement_line,
            "[结果结算] 实际=UP | M2-Z=HIT | M3=HIT | lag=1289ms",
        )
        self.assertIn("[双模型] RESEARCH ONLY", rendered)
        self.assertNotIn("动量", rendered)

    def test_compact_status_keeps_only_window_health_and_safety(self):
        dashboard = load_module()

        rendered = dashboard.render_compact_status(live_state(settled=False), 1_160_000)

        self.assertIn("[窗口] 08:16:40→08:26:40 | 结算倒计时=07:20", rendered)
        self.assertIn(
            "[状态] live_shadow=RUNNING | RESEARCH ONLY | NO TRADE",
            rendered,
        )
        self.assertEqual(len(rendered.splitlines()), 2)
        for verbose_field in ("OOS", "snapshot_age", "LogLoss", "研究EV"):
            self.assertNotIn(verbose_field, rendered)

    def test_prediction_summary_counts_only_frozen_directional_votes(self):
        dashboard = load_module()
        candidates = live_state(settled=False)["events"][0]["candidates"]

        summary = dashboard.format_prediction_summary(candidates)

        self.assertEqual(
            summary.parts,
            ("M2-Z=UP 62.1%", "M2+动量=UP 58.0%", "M3=WAIT"),
        )
        self.assertEqual(summary.majority, "UP 2:0")

        momentum = candidates["m2_z_momentum.v2"]["prediction"]
        momentum["up_probability"] = 0.42
        momentum["down_probability"] = 0.58
        tied = dashboard.format_prediction_summary(candidates)
        self.assertEqual(tied.majority, "分歧 1:1")

    def test_compact_status_does_not_keep_expired_window_at_zero_countdown(self):
        dashboard = load_module()

        rendered = dashboard.render_compact_status(live_state(settled=False), 1_600_000)

        self.assertIn("[窗口] 上一窗口已到结算边界，等待后台切换下一窗口", rendered)
        self.assertNotIn("结算倒计时=00:00", rendered)

    def test_lifecycle_events_emit_stable_start_complete_and_settlement_records(self):
        dashboard = load_module()
        partial_state = live_state(settled=False)

        partial_events = dashboard.lifecycle_events(partial_state)

        self.assertEqual(
            partial_events[0],
            (
                "window:live-event:1000000",
                "[窗口开始] 08:16:40→08:26:40 | M2出数=08:18:40 | M3出数=08:19:40",
            ),
        )
        self.assertTrue(partial_events[1][0].startswith("prediction-start:live-event:"))
        self.assertEqual(
            partial_events[1][1],
            "[预测开始] M2-Z=UP 62.1% | M2+动量=UP 58.0% | M3=WAIT | 多数=UP 2:0",
        )
        self.assertFalse(any(key.startswith("prediction-complete:") for key, _ in partial_events))

        complete_state = live_state(settled=True)
        m3_prediction = complete_state["events"][0]["candidates"][
            "m3_distance_shadow.v2"
        ]["prediction"]
        m3_prediction["up_probability"] = 0.3
        m3_prediction["down_probability"] = 0.7
        complete_events = dashboard.lifecycle_events(complete_state)

        complete_line = next(
            line for key, line in complete_events if key.startswith("prediction-complete:")
        )
        self.assertEqual(
            complete_line,
            "[预测完成] M2-Z=UP 62.1% | M2+动量=UP 58.0% | M3=DOWN 70.0% | 多数=UP 2:1",
        )
        self.assertIn(
            (
                "settlement:live-event:1601289",
                "[结果结算] 实际=UP | M2-Z=HIT | M2+动量=MISS | M3=HIT | lag=1289ms",
            ),
            complete_events,
        )

        complete_state["updated_at_ms"] += 5_000
        self.assertEqual(complete_events, dashboard.lifecycle_events(complete_state))

    def test_not_evaluable_candidate_completes_prediction_without_casting_vote(self):
        dashboard = load_module()
        state = live_state(settled=False)
        m3 = state["events"][0]["candidates"]["m3_distance_shadow.v2"]
        m3["lifecycle"] = "not_evaluable"
        m3["reason"] = "stale_snapshot"

        events = dashboard.lifecycle_events(state)

        complete_line = next(
            line for key, line in events if key.startswith("prediction-complete:")
        )
        self.assertEqual(
            complete_line,
            "[预测完成] M2-Z=UP 62.1% | M2+动量=UP 58.0% | "
            "M3=不可评估(stale_snapshot) | 多数=UP 2:0",
        )

    def test_cli_status_and_events_modes_are_separate(self):
        state = live_state(settled=False)
        with tempfile.TemporaryDirectory() as temp_dir:
            state_path = pathlib.Path(temp_dir) / "state.json"
            report_path = pathlib.Path(temp_dir) / "report.json"
            state_path.write_text(json.dumps(state), encoding="utf-8")
            report_path.write_text(json.dumps(report()), encoding="utf-8")

            status = subprocess.run(
                [
                    "python3",
                    str(MODULE_PATH),
                    "--mode",
                    "status",
                    "--state",
                    str(state_path),
                    "--report",
                    str(report_path),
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
                    "--report",
                    str(report_path),
                ],
                check=False,
                capture_output=True,
                text=True,
            )

        self.assertEqual(status.returncode, 0, status.stderr)
        self.assertEqual(status.stdout.count("\n"), 2)
        self.assertNotIn("OOS", status.stdout)
        self.assertEqual(events.returncode, 0, events.stderr)
        self.assertIn("window:live-event:1000000\t[窗口开始]", events.stdout)
        self.assertIn("prediction-start:live-event:", events.stdout)

    def test_partial_prediction_shows_start_output_time_and_m3_countdown(self):
        dashboard = load_module()
        rendered = dashboard.render_dashboard(live_state(settled=False), report(), 1_160_000)

        self.assertIn("[三模型] RESEARCH ONLY · NO TRADE · actionable=false", rendered)
        self.assertIn(
            "[窗口] ID=live-event · 开始=08:16:40 · 结算=08:26:40 · 剩余=07:20",
            rendered,
        )
        self.assertIn(
            "[模型1 M2-Z] P(UP)=0.6210 · P(DOWN)=0.3790 · 倾向=UP · "
            "出数=08:18:40.500 · snapshot_age=100ms",
            rendered,
        )
        self.assertIn(
            "[模型2 M2-Z+动量] P(UP)=0.5800 · P(DOWN)=0.4200 · 倾向=UP",
            rendered,
        )
        self.assertIn(
            "[模型3 M3距离] WAIT · 预计出数=08:19:40 · 倒计时=00:20",
            rendered,
        )

    def test_settled_event_shows_prices_outcome_results_and_oos_metrics(self):
        dashboard = load_module()
        state = live_state(settled=True)
        rendered = dashboard.render_dashboard(state, report(), 1_601_289)

        self.assertIn(
            "[结算] 开盘=100.0000 · 结算=101.0000 · 变化=+1.0000/+100.00bps · "
            "实际=UP · 时间=08:26:41.289 · lag=1289ms · source=AggTradeLast",
            rendered,
        )
        self.assertIn(
            "[结果] M2-Z=HIT/Brier=0.143641 · M2-Z+动量=MISS/Brier=0.336400 · "
            "M3距离=HIT/Brier=0.090000",
            rendered,
        )
        self.assertIn(
            "[OOS 模型1 M2-Z] n=84 · Brier=0.227500 · LogLoss=0.651000 · "
            "AUC=0.680000 · ECE=0.090000",
            rendered,
        )
        self.assertIn("[安全] 研究观察 · 禁止交易 · actionable=false", rendered)

    def test_new_waiting_window_keeps_previous_settlement_and_results_visible(self):
        dashboard = load_module()
        state = live_state(settled=True)
        next_event = live_state(settled=False)["events"][0]
        next_event["event_cluster_id"] = "next-live-event"
        next_event["window_start_ms"] = 1_600_000
        next_event["target_settlement_ms"] = 2_200_000
        next_event["settlement"] = None
        state["events"].append(next_event)

        rendered = dashboard.render_dashboard(state, report(), 1_700_000)

        self.assertIn("[窗口] ID=next-live-event", rendered)
        self.assertIn("[结算] 等待固定边界结果", rendered)
        self.assertIn(
            "[上次结算] 开盘=100.0000 · 结算=101.0000 · 变化=+1.0000/+100.00bps · "
            "实际=UP · 时间=08:26:41.289 · lag=1289ms · source=AggTradeLast",
            rendered,
        )
        self.assertIn(
            "[上次结果] M2-Z=HIT/Brier=0.143641 · M2-Z+动量=MISS/Brier=0.336400 · "
            "M3距离=HIT/Brier=0.090000",
            rendered,
        )

    def test_missing_or_stale_state_is_explicit(self):
        dashboard = load_module()
        self.assertIn(
            "[三模型] 等待后台首次出数 · RESEARCH ONLY · NO TRADE",
            dashboard.render_dashboard({}, {}, 2_000_000),
        )
        rendered = dashboard.render_dashboard(live_state(settled=False), report(), 2_000_000)
        self.assertIn("[健康] live_shadow=STALE", rendered)


def live_state(settled):
    candidates = {
        "m2_z_only.v2": candidate(
            "m2_z_only",
            1_120_000,
            0.621,
            1_120_500,
            100,
            result="hit" if settled else None,
            brier=0.143641 if settled else None,
        ),
        "m2_z_momentum.v2": candidate(
            "m2_z_momentum",
            1_120_000,
            0.58,
            1_120_500,
            100,
            result="miss" if settled else None,
            brier=0.3364 if settled else None,
        ),
        "m3_distance_shadow.v2": candidate(
            "m3_distance_shadow",
            1_180_000,
            0.7 if settled else None,
            1_180_400 if settled else None,
            500 if settled else None,
            result="hit" if settled else None,
            brier=0.09 if settled else None,
        ),
    }
    event = {
        "event_cluster_id": "live-event",
        "anchor_sample_time_ms": 1_000_500,
        "window_start_ms": 1_000_000,
        "target_settlement_ms": 1_600_000,
        "strike_price": 100.0,
        "m0_remaining_volatility_bps": 10.0,
        "candidates": candidates,
        "settlement": None,
        "actionable": False,
    }
    if settled:
        event["settlement"] = {
            "target_settlement_ms": 1_600_000,
            "settlement_time_ms": 1_601_289,
            "settlement_price_source": "AggTradeLast",
            "lag_ms": 1_289,
            "strike_price": 100.0,
            "settlement_price": 101.0,
            "price_change_usdt": 1.0,
            "price_change_bps": 100.0,
            "outcome": "up",
        }
    return {
        "schema_version": "ten-minute-m2-live-shadow.v1",
        "identity_sha256": "identity",
        "updated_at_ms": 1_601_289 if settled else 1_159_500,
        "events": [event],
        "actionable": False,
    }


def candidate(name, scheduled, probability, predicted_at, snapshot_age, result, brier):
    prediction = None
    if probability is not None:
        prediction = {
            "candidate": name,
            "model_version": f"{name}.v2-test",
            "scheduled_observation_ms": scheduled,
            "predicted_at_ms": predicted_at,
            "snapshot_time_ms": scheduled - snapshot_age,
            "snapshot_age_ms": snapshot_age,
            "observation_id": f"{name}-snapshot",
            "up_probability": probability,
            "down_probability": 1.0 - probability,
            "feature_values": [1.0],
            "actionable": False,
        }
    return {
        "candidate": name,
        "lifecycle": "settled" if result else ("predicted" if prediction else "waiting_for_observation"),
        "scheduled_observation_ms": scheduled,
        "prediction": prediction,
        "reason": None,
        "result": result,
        "brier": brier,
        "actionable": False,
    }


def report():
    candidates = {}
    for name, brier in [
        ("m2_z_only.v2", 0.2275),
        ("m2_z_momentum.v2", 0.2328),
        ("m3_distance_shadow.v2", 0.1933),
    ]:
        candidates[name] = {
            "candidate": name.removesuffix(".v2"),
            "readiness": "accumulating",
            "events": 84,
            "metrics": {
                "events": 84,
                "brier": brier,
                "log_loss": 0.651,
                "auc": 0.68,
                "ece": 0.09,
                "calibration_intercept": 0.0,
                "calibration_slope": 1.0,
                "high_confidence_events": 10,
                "high_confidence_errors": 2,
                "high_confidence_error_rate": 0.2,
            },
            "blockers": ["future_events<1000"],
            "actionable": False,
        }
    return {
        "schema_version": "ten-minute-m2-future-oos.v2",
        "identity_sha256": "identity",
        "generated_at_ms": 1_601_000,
        "total_events": 252,
        "independent_events": 84,
        "candidates": candidates,
        "actionable": False,
    }


if __name__ == "__main__":
    unittest.main()
