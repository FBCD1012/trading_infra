import importlib.util
import pathlib
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
MODULE_PATH = ROOT / "scripts" / "lib" / "ten_minute_m2_dashboard.py"


def load_module():
    spec = importlib.util.spec_from_file_location("ten_minute_m2_dashboard", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class TenMinuteM2DashboardTests(unittest.TestCase):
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
