import importlib.util
import io
import json
import math
import pathlib
import subprocess
import tempfile
import unittest
import zipfile


ROOT = pathlib.Path(__file__).resolve().parents[2]
MODULE_PATH = ROOT / "scripts" / "lib" / "binance_vision_replay.py"


def load_module():
    if not MODULE_PATH.exists():
        raise AssertionError(f"historical replay module is missing: {MODULE_PATH}")
    spec = importlib.util.spec_from_file_location("binance_vision_replay", MODULE_PATH)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class BinanceVisionArchiveContractTests(unittest.TestCase):
    def test_path_v2_live_feature_math_matches_golden_vector(self):
        replay = load_module()
        fixture = json.loads(
            (ROOT / "tests" / "fixtures" / "path_risk_v2_trade_golden_v1.json").read_text()
        )
        trades = [
            replay.AggregateTrade(
                aggregate_id=row["aggregate_trade_id"],
                price=row["price"],
                quantity=row["quantity"],
                first_trade_id=row["aggregate_trade_id"],
                last_trade_id=row["aggregate_trade_id"],
                timestamp_ms=row["timestamp_ms"],
                buyer_was_maker=not row["aggressive_buy"],
            )
            for row in fixture["trades"]
        ]

        actual = replay.build_path_v2_observation_features(
            trades,
            fixture["scheduled_observation_ms"],
            fixture["max_observation_age_ms"],
        )

        self.assert_nested_float_equal(actual, fixture["expected"], tolerance=1e-12)

    def assert_nested_float_equal(self, actual, expected, tolerance):
        if isinstance(expected, dict):
            self.assertEqual(set(actual), set(expected))
            for key in expected:
                self.assert_nested_float_equal(actual[key], expected[key], tolerance)
        elif isinstance(expected, list):
            self.assertEqual(len(actual), len(expected))
            for left, right in zip(actual, expected):
                self.assert_nested_float_equal(left, right, tolerance)
        elif isinstance(expected, float):
            self.assertAlmostEqual(actual, expected, delta=tolerance)
        else:
            self.assertEqual(actual, expected)

    def test_aggregate_trade_parser_accepts_header_and_normalizes_microseconds(self):
        replay = load_module()
        rows = [
            [
                "agg_trade_id",
                "price",
                "quantity",
                "first_trade_id",
                "last_trade_id",
                "transact_time",
                "is_buyer_maker",
            ],
            ["2", "100.20", "0.3", "20", "21", "1735689600200000", "false"],
            ["1", "100.10", "0.2", "10", "11", "1735689600100000", "true"],
            ["2", "100.20", "0.3", "20", "21", "1735689600200000", "false"],
        ]

        trades = replay.parse_agg_trade_rows(rows)

        self.assertEqual([trade.aggregate_id for trade in trades], [1, 2])
        self.assertEqual(
            [trade.timestamp_ms for trade in trades],
            [1_735_689_600_100, 1_735_689_600_200],
        )
        self.assertEqual(trades[1].price, 100.20)

    def test_aggregate_trade_parser_accepts_headerless_futures_rows(self):
        replay = load_module()

        trades = replay.parse_agg_trade_rows(
            [["7", "101.5", "0.4", "70", "71", "60010", "true"]]
        )

        self.assertEqual(len(trades), 1)
        self.assertEqual(trades[0].aggregate_id, 7)
        self.assertEqual(trades[0].timestamp_ms, 60_010)
        self.assertEqual(trades[0].price, 101.5)

    def test_conflicting_duplicate_trade_is_rejected(self):
        replay = load_module()
        rows = [
            ["7", "101.5", "0.4", "70", "71", "60010", "true"],
            ["7", "102.5", "0.4", "70", "71", "60010", "true"],
        ]

        with self.assertRaisesRegex(ValueError, "conflicting aggregate trade"):
            replay.parse_agg_trade_rows(rows)

    def test_checksum_mismatch_fails_closed(self):
        replay = load_module()

        with self.assertRaisesRegex(ValueError, "checksum mismatch"):
            replay.verify_checksum(b"archive", "0" * 64 + "  archive.zip")

    def test_zip_and_kline_parser_accept_binance_daily_schema(self):
        replay = load_module()
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as archive:
            archive.writestr(
                "BTCUSDT-1m.csv",
                "open_time,open,high,low,close,volume,close_time\n"
                "1200000,99,101,98,100.5,12,1259999\n",
            )

        rows = replay.zip_csv_rows(buffer.getvalue())
        klines = replay.parse_kline_rows(rows)

        self.assertEqual(
            klines,
            [replay.Kline(open_time_ms=1_200_000, close_time_ms=1_259_999, close=100.5)],
        )

    def test_streaming_replay_trade_loader_discards_irrelevant_window_regions(self):
        replay = load_module()
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w") as archive:
            archive.writestr(
                "BTCUSDT-aggTrades.csv",
                "1,100,1,1,1,1200100,false\n"
                "2,100,1,2,2,1230000,false\n"
                "3,101,1,3,3,1258000,false\n"
                "4,102,1,4,4,1380000,false\n"
                "5,999,1,5,5,1400000,false\n",
            )

        trades = replay.parse_replay_agg_trade_zip(buffer.getvalue())

        self.assertEqual([trade.aggregate_id for trade in trades], [1, 3, 4])


class TenMinuteReplayContractTests(unittest.TestCase):
    def test_reconstruction_is_causal_and_matches_fixed_window_math(self):
        replay = load_module()
        self.assertTrue(hasattr(replay, "Kline"), "Kline replay contract is missing")
        self.assertTrue(
            hasattr(replay, "reconstruct_ten_minute_events"),
            "ten-minute replay contract is missing",
        )
        start = 1_200_000
        trades = [
            trade(replay, 1, start + 100, 100.0),
            trade(replay, 2, start + 59_900, 100.5),
            trade(replay, 3, start + 119_900, 101.0),
            trade(replay, 4, start + 120_100, 999.0),
            trade(replay, 5, start + 179_900, 102.0),
            trade(replay, 6, start + 180_100, 888.0),
            trade(replay, 7, start + 600_100, 103.0),
        ]
        closes = [99.0, 99.1, 99.3, 99.2, 99.5, 99.4, 99.8, 99.7, 99.9, 100.0]
        klines = [
            replay.Kline(
                open_time_ms=start - 600_000 + index * 60_000,
                close_time_ms=start - 600_000 + (index + 1) * 60_000 - 1,
                close=price,
            )
            for index, price in enumerate(closes)
        ]

        events, rejections = replay.reconstruct_ten_minute_events(
            trades, klines, start, start + 600_000
        )

        self.assertEqual(rejections, {})
        self.assertEqual(len(events), 1)
        event = events[0]
        self.assertEqual(event["window_start_ms"], start)
        self.assertEqual(event["target_settlement_ms"], start + 600_000)
        self.assertEqual(event["strike_price"], 100.0)
        self.assertEqual(event["settlement_price"], 103.0)
        self.assertEqual(event["settlement_lag_ms"], 100)
        self.assertTrue(event["actual_up"])
        self.assertEqual(event["source_quality"], "reconstructed")

        m2 = event["phases"]["m2"]
        m3 = event["phases"]["m3"]
        self.assertEqual(m2["observation_time_ms"], start + 119_900)
        self.assertEqual(m2["current_price"], 101.0)
        self.assertEqual(m3["observation_time_ms"], start + 179_900)
        self.assertEqual(m3["current_price"], 102.0)
        self.assertNotEqual(m2["current_price"], 999.0)
        self.assertNotEqual(m3["current_price"], 888.0)
        self.assertAlmostEqual(
            m2["price_change_60s_bps"], (101.0 / 100.5 - 1.0) * 10_000.0
        )
        variance_sum = sum(
            (math.log(right / left) * 10_000.0) ** 2
            for left, right in zip(closes, closes[1:])
        )
        expected_volatility = math.sqrt(variance_sum) * math.sqrt(599_900 / 540_000)
        self.assertAlmostEqual(
            event["m0_remaining_volatility_bps"], expected_volatility
        )
        expected_distance = (101.0 / 100.0 - 1.0) * 10_000.0
        self.assertAlmostEqual(m2["distance_to_strike_bps"], expected_distance)
        self.assertAlmostEqual(
            m2["z_remaining"],
            expected_distance / (expected_volatility * math.sqrt(480 / 600)),
        )

    def test_stale_phase_trade_rejects_the_whole_paired_event(self):
        replay = load_module()
        self.assertTrue(
            hasattr(replay, "reconstruct_ten_minute_events"),
            "ten-minute replay contract is missing",
        )
        start = 1_200_000
        trades = [
            trade(replay, 1, start + 100, 100.0),
            trade(replay, 2, start + 117_999, 101.0),
            trade(replay, 3, start + 179_900, 102.0),
            trade(replay, 4, start + 600_100, 103.0),
        ]

        events, rejections = replay.reconstruct_ten_minute_events(
            trades, stable_klines(replay, start), start, start + 600_000
        )

        self.assertEqual(events, [])
        self.assertEqual(rejections, {"stale_m2_trade": 1})

    def test_flat_settlement_is_rejected_without_binary_label(self):
        replay = load_module()
        self.assertTrue(
            hasattr(replay, "reconstruct_ten_minute_events"),
            "ten-minute replay contract is missing",
        )
        start = 1_200_000
        trades = [
            trade(replay, 1, start + 100, 100.0),
            trade(replay, 2, start + 59_900, 100.0),
            trade(replay, 3, start + 119_900, 101.0),
            trade(replay, 4, start + 179_900, 102.0),
            trade(replay, 5, start + 600_100, 100.0),
        ]

        events, rejections = replay.reconstruct_ten_minute_events(
            trades, stable_klines(replay, start), start, start + 600_000
        )

        self.assertEqual(events, [])
        self.assertEqual(rejections, {"flat_settlement": 1})


class ReconstructedPathContractTests(unittest.TestCase):
    def test_record_extrema_path_preserves_order_and_discards_interior_prices(self):
        replay = load_module()
        observation_time_ms = 1_000
        observation_price = 100.0
        trades = [
            trade(replay, 1, 1_100, 101.0),
            trade(replay, 2, 1_200, 100.5),
            trade(replay, 3, 1_300, 99.0),
            trade(replay, 4, 1_300, 102.0),
            trade(replay, 5, 1_400, 101.5),
            trade(replay, 6, 2_100, 50.0),
        ]

        points = replay.record_extrema_path(
            trades,
            observation_time_ms=observation_time_ms,
            observation_price=observation_price,
            target_settlement_ms=2_000,
            settlement_price=101.0,
        )

        self.assertEqual(
            [(point["offset_ms"], round(point["return_bps"], 8)) for point in points],
            [
                (0, 0.0),
                (100, 100.0),
                (300, -100.0),
                (300, 200.0),
                (1_000, 100.0),
            ],
        )

    def test_path_training_events_keep_m2_m3_boundaries_and_price_only_features(self):
        replay = load_module()
        event = reconstructed_event()
        trades = [
            trade(replay, 1, 1_139_900, 99.0),
            trade(replay, 2, 1_259_900, 100.0),
            trade(replay, 3, 1_289_900, 100.5),
            trade(replay, 4, 1_309_900, 100.8),
            trade(replay, 5, 1_319_900, 101.0),
            trade(replay, 6, 1_329_900, 101.5),
            trade(replay, 7, 1_349_900, 100.5),
            trade(replay, 8, 1_379_900, 102.0),
            trade(replay, 9, 1_389_900, 103.0),
            trade(replay, 10, 1_500_000, 99.0),
            trade(replay, 11, 1_800_100, 103.0),
        ]

        path_events = replay.build_reconstructed_path_events([event], trades)

        self.assertEqual(len(path_events), 1)
        phases = path_events[0]["phases"]
        self.assertEqual(set(phases), {"m2", "m3"})
        self.assertEqual(phases["m2"]["observation_time_ms"], 1_319_900)
        self.assertEqual(phases["m3"]["observation_time_ms"], 1_379_900)
        self.assertAlmostEqual(
            phases["m2"]["price_change_bps"]["180"],
            (101.0 / 99.0 - 1.0) * 10_000.0,
        )
        self.assertAlmostEqual(
            phases["m3"]["price_change_bps"]["30"],
            (102.0 / 100.5 - 1.0) * 10_000.0,
        )
        self.assertGreater(phases["m2"]["max_up_bps"], 0.0)
        self.assertGreater(phases["m2"]["max_down_bps"], 0.0)
        self.assertEqual(phases["m2"]["path_points"][-1]["offset_ms"], 480_100)
        self.assertEqual(phases["m3"]["path_points"][-1]["offset_ms"], 420_100)
        self.assertEqual(path_events[0]["source_quality"], "reconstructed")
        self.assertFalse(path_events[0]["actionable"])

    def test_path_artifact_is_deterministic_and_records_source_checksums(self):
        replay = load_module()
        event = reconstructed_event()
        event["phases"]["m2"].update(
            {
                "price_change_bps": {"10": 1.0, "30": 2.0, "60": 3.0, "180": 4.0},
                "max_up_bps": 5.0,
                "max_down_bps": 2.0,
                "max_up_offset_ms": 1_000,
                "max_down_offset_ms": 2_000,
                "path_points": [{"offset_ms": 0, "return_bps": 0.0}],
            }
        )
        event["phases"]["m3"].update(event["phases"]["m2"] | {"phase": "m3"})
        event["actionable"] = False
        manifest_fields = {
            "range_start": "2026-05-24",
            "range_end": "2026-08-21",
            "archives": [{"path": "a.zip", "sha256": "abc"}],
        }

        first = replay.build_path_artifact_payloads([event], manifest_fields)
        second = replay.build_path_artifact_payloads([event], dict(reversed(list(manifest_fields.items()))))

        self.assertEqual(first, second)
        manifest = json.loads(first["source_manifest_v1.json"])
        dataset = json.loads(first["path_dataset_v1.json"])
        self.assertEqual(manifest["protocol_version"], "ten_minute_binance_vision_path_replay.v1")
        self.assertEqual(manifest["archives"], [{"path": "a.zip", "sha256": "abc"}])
        self.assertEqual(dataset["source_quality"], "reconstructed")
        self.assertFalse(dataset["actionable"])
        self.assertEqual(dataset["events"][0]["event_cluster_id"], event["event_cluster_id"])

    def test_streaming_path_builder_matches_batch_builder(self):
        replay = load_module()
        event = reconstructed_event()
        trades = [
            trade(replay, 1, 1_139_900, 99.0),
            trade(replay, 2, 1_259_900, 100.0),
            trade(replay, 3, 1_289_900, 100.5),
            trade(replay, 4, 1_309_900, 100.8),
            trade(replay, 5, 1_319_900, 101.0),
            trade(replay, 6, 1_329_900, 101.5),
            trade(replay, 7, 1_349_900, 100.5),
            trade(replay, 8, 1_379_900, 102.0),
            trade(replay, 9, 1_389_900, 103.0),
            trade(replay, 10, 1_500_000, 99.0),
            trade(replay, 11, 1_800_100, 103.0),
        ]

        batch = replay.build_reconstructed_path_events([event], trades)
        streamed = replay.build_reconstructed_path_events_streaming(
            [event], iter(trades)
        )

        self.assertEqual(streamed, batch)

    def test_v2_historical_features_are_causal_and_never_synthesize_order_book(self):
        replay = load_module()
        event = reconstructed_event()
        prefix = [
            trade(replay, 1, 1_139_900, 99.0),
            trade(replay, 2, 1_259_900, 100.0),
            trade(replay, 3, 1_289_900, 100.5),
            trade(replay, 4, 1_309_900, 100.8),
            trade(replay, 5, 1_319_900, 101.0),
            trade(replay, 6, 1_329_900, 101.5),
            trade(replay, 7, 1_349_900, 100.5),
            trade(replay, 8, 1_379_900, 102.0),
            trade(replay, 9, 1_389_900, 103.0),
        ]
        first = replay.build_reconstructed_path_events_streaming(
            [event], iter(prefix + [trade(replay, 10, 1_500_000, 80.0)]),
            include_v2_features=True,
        )
        second = replay.build_reconstructed_path_events_streaming(
            [event], iter(prefix + [trade(replay, 10, 1_500_000, 120.0)]),
            include_v2_features=True,
        )

        for phase_name in ("m2", "m3"):
            first_features = first[0]["phases"][phase_name]["historical_features_v2"]
            second_features = second[0]["phases"][phase_name]["historical_features_v2"]
            self.assertEqual(first_features, second_features)
            self.assertNotEqual(
                first[0]["phases"][phase_name]["future_path_variation_v2"],
                second[0]["phases"][phase_name]["future_path_variation_v2"],
            )
            self.assertIsNone(first_features["microstructure_features"])
            self.assertGreater(
                first_features["variation_by_horizon_secs"]["180"]["realized_variance"],
                0.0,
            )
            self.assertGreater(first_features["trade_arrival_intensity_180s"], 0.0)

        payloads = replay.build_path_v2_artifact_payloads(
            first,
            {"archives": [{"path": "verified.zip", "sha256": "abc"}]},
        )
        v1_payloads = replay.build_path_artifact_payloads(first, {"archives": []})
        dataset = json.loads(payloads["path_v2_dataset_v1.json"])
        v1_dataset = json.loads(v1_payloads["path_dataset_v1.json"])
        manifest = json.loads(payloads["source_manifest_v2.json"])
        self.assertEqual(
            dataset["schema_version"], "ten_minute_path_risk_v2_dataset.v1"
        )
        self.assertFalse(dataset["actionable"])
        self.assertEqual(dataset["source_quality"], "reconstructed")
        self.assertNotIn("obi", json.dumps(dataset).lower())
        self.assertNotIn("path_points", json.dumps(dataset))
        self.assertNotIn("historical_features_v2", json.dumps(v1_dataset))
        self.assertEqual(
            manifest["artifact_sha256"]["path_v2_dataset_v1.json"],
            replay.sha256_text(payloads["path_v2_dataset_v1.json"]),
        )

    def test_path_builder_cli_is_explicit_and_refuses_existing_output(self):
        script = ROOT / "scripts" / "build_ten_minute_binance_vision_path_replay.py"
        help_result = subprocess.run(
            ["python3", str(script), "--help"],
            cwd=ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        self.assertEqual(help_result.returncode, 0, help_result.stdout)
        for option in ("--replay-dir", "--output-dir", "--v2-only"):
            self.assertIn(option, help_result.stdout)

        with tempfile.TemporaryDirectory() as temp:
            output = pathlib.Path(temp) / "existing"
            output.mkdir()
            result = subprocess.run(
                [
                    "python3",
                    str(script),
                    "--replay-dir",
                    str(pathlib.Path(temp) / "missing"),
                    "--output-dir",
                    str(output),
                ],
                cwd=ROOT,
                text=True,
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                check=False,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("already exists", result.stdout)

    def test_completed_path_artifact_is_compressed_without_changing_payload(self):
        replay = load_module()
        event = reconstructed_event()
        for phase in event["phases"].values():
            phase.update(
                {
                    "price_change_bps": {"10": 1.0, "30": 2.0, "60": 3.0, "180": 4.0},
                    "max_up_bps": 5.0,
                    "max_down_bps": 2.0,
                    "max_up_offset_ms": 1_000,
                    "max_down_offset_ms": 2_000,
                    "path_points": [{"offset_ms": 0, "return_bps": 0.0}],
                }
            )
        event["actionable"] = False
        payloads = replay.build_path_artifact_payloads([event], {"archives": []})

        with tempfile.TemporaryDirectory() as temp:
            output = pathlib.Path(temp) / "path-run"
            replay.write_artifact_directory(output, payloads)
            original = (output / "path_dataset_v1.json").read_bytes()

            compressed = replay.compress_path_dataset(output)

            self.assertEqual(compressed.name, "path_dataset_v1.json.gz")
            self.assertFalse((output / "path_dataset_v1.json").exists())
            import gzip

            self.assertEqual(gzip.decompress(compressed.read_bytes()), original)

    def test_completed_v2_path_artifact_is_compressed_without_changing_payload(self):
        replay = load_module()
        event = reconstructed_event()
        variation = {
            "realized_variance": 0.01,
            "positive_semivariance": 0.006,
            "negative_semivariance": 0.004,
            "bipower_variation": 0.008,
            "jump_variation": 0.002,
            "jump_ratio": 0.2,
            "realized_quarticity": 0.0001,
            "trade_count": 3,
            "aggressive_trade_imbalance": 0.1,
            "high_low_range_bps": 5.0,
        }
        for phase in event["phases"].values():
            phase["historical_features_v2"] = {
                "variation_by_horizon_secs": {
                    str(seconds): variation for seconds in (10, 30, 60, 180)
                },
                "volatility_of_volatility": 0.01,
                "trade_arrival_intensity_180s": 0.5,
                "aggressive_trade_imbalance_180s": 0.1,
                "high_low_range_180s_bps": 5.0,
                "microstructure_features": None,
            }
            phase["future_path_variation_v2"] = variation
        event["actionable"] = False
        payloads = replay.build_path_v2_artifact_payloads([event], {"archives": []})

        with tempfile.TemporaryDirectory() as temp:
            output = pathlib.Path(temp) / "path-v2-run"
            replay.write_artifact_directory(output, payloads)
            original = (output / "path_v2_dataset_v1.json").read_bytes()

            compressed = replay.compress_path_v2_dataset(output)

            self.assertEqual(compressed.name, "path_v2_dataset_v1.json.gz")
            self.assertFalse((output / "path_v2_dataset_v1.json").exists())
            import gzip

            self.assertEqual(gzip.decompress(compressed.read_bytes()), original)


class ReplayArtifactContractTests(unittest.TestCase):
    def test_builder_cli_exposes_only_explicit_isolated_inputs_and_outputs(self):
        script = ROOT / "scripts" / "build_ten_minute_binance_vision_replay.py"
        result = subprocess.run(
            ["python3", str(script), "--help"],
            cwd=ROOT,
            text=True,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            check=False,
        )
        self.assertEqual(result.returncode, 0, result.stdout)
        for option in (
            "--start",
            "--end",
            "--archive-dir",
            "--live-ledger",
            "--output-dir",
            "--minimum-common-events",
        ):
            self.assertIn(option, result.stdout)

    def test_artifacts_are_deterministic_and_existing_output_is_never_overwritten(self):
        replay = load_module()
        event = reconstructed_event()
        payloads_a = replay.build_artifact_payloads(
            [event], {"range_start_ms": 1_200_000, "range_end_ms": 1_800_000}, {}
        )
        payloads_b = replay.build_artifact_payloads(
            [event], {"range_end_ms": 1_800_000, "range_start_ms": 1_200_000}, {}
        )
        self.assertEqual(payloads_a, payloads_b)
        self.assertEqual(
            set(payloads_a),
            {
                "manifest.json",
                "reconstructed_events.csv",
                "reconstructed_dataset.json",
                "overlap_audit.json",
            },
        )
        manifest = json.loads(payloads_a["manifest.json"])
        self.assertEqual(manifest["protocol_version"], "ten_minute_binance_vision_replay.v1")
        self.assertEqual(manifest["source_quality"], "reconstructed")
        self.assertEqual(manifest["artifact_sha256"]["reconstructed_dataset.json"], replay.sha256_text(payloads_a["reconstructed_dataset.json"]))

        with tempfile.TemporaryDirectory() as temp:
            output = pathlib.Path(temp) / "run"
            replay.write_artifact_directory(output, payloads_a)
            first = (output / "manifest.json").read_bytes()
            with self.assertRaisesRegex(FileExistsError, "already exists"):
                replay.write_artifact_directory(output, payloads_a)
            self.assertEqual((output / "manifest.json").read_bytes(), first)

    def test_overlap_audit_blocks_label_mismatch_and_reports_phase_errors(self):
        replay = load_module()
        event = reconstructed_event()
        rows = live_rows_for(event)
        rows[1]["actual_up"] = "false"

        audit = replay.audit_live_overlap([event], rows, minimum_common_events=1)

        self.assertEqual(audit["common_events"], 1)
        self.assertEqual(audit["common_phase_rows"], 2)
        self.assertEqual(audit["boundary_match_rate"], 1.0)
        self.assertEqual(audit["label_match_rate"], 0.5)
        self.assertIn("label_mismatch", audit["hard_blockers"])
        self.assertAlmostEqual(
            audit["phase_errors"]["m2"]["current_price"]["max_abs"], 0.25
        )
        self.assertEqual(
            audit["phase_errors"]["m2"]["current_price"]["max_event_window_start_ms"],
            1_200_000,
        )
        self.assertAlmostEqual(
            audit["phase_errors"]["m2"]["current_price"]["p95_abs"], 0.25
        )

    def test_overlap_audit_requires_enough_complete_paired_events(self):
        replay = load_module()
        event = reconstructed_event()

        audit = replay.audit_live_overlap(
            [event], live_rows_for(event), minimum_common_events=2
        )

        self.assertEqual(audit["complete_common_events"], 1)
        self.assertIn("insufficient_overlap", audit["hard_blockers"])


def reconstructed_event():
    return {
        "event_cluster_id": "binance-vision-v1-1200000",
        "window_start_ms": 1_200_000,
        "target_settlement_ms": 1_800_000,
        "anchor_time_ms": 1_200_100,
        "anchor_lag_ms": 100,
        "strike_price": 100.0,
        "settlement_time_ms": 1_800_100,
        "settlement_lag_ms": 100,
        "settlement_price": 103.0,
        "actual_up": True,
        "m0_remaining_volatility_bps": 12.0,
        "source_quality": "reconstructed",
        "phases": {
            "m2": {
                "phase": "m2",
                "scheduled_observation_ms": 1_320_000,
                "observation_time_ms": 1_319_900,
                "snapshot_age_ms": 100,
                "current_price": 101.0,
                "distance_to_strike_bps": 100.0,
                "remaining_secs": 480,
                "z_remaining": 9.316949906,
                "price_change_60s_bps": 49.75124378,
            },
            "m3": {
                "phase": "m3",
                "scheduled_observation_ms": 1_380_000,
                "observation_time_ms": 1_379_900,
                "snapshot_age_ms": 100,
                "current_price": 102.0,
                "distance_to_strike_bps": 200.0,
                "remaining_secs": 420,
                "z_remaining": 19.92047682,
                "price_change_60s_bps": 99.00990099,
            },
        },
    }


def live_rows_for(event):
    rows = []
    for phase_name, phase in event["phases"].items():
        rows.append(
            {
                "event_cluster_id": "tmp-event-v1-1200000",
                "phase": phase_name,
                "observation_time_ms": str(phase["observation_time_ms"]),
                "scheduled_phase_time_ms": str(phase["scheduled_observation_ms"]),
                "target_settlement_ms": str(event["target_settlement_ms"]),
                "strike_price": str(event["strike_price"]),
                "current_price": str(phase["current_price"] + (0.25 if phase_name == "m2" else 0.0)),
                "distance_to_strike_bps": str(phase["distance_to_strike_bps"]),
                "remaining_volatility_bps": str(event["m0_remaining_volatility_bps"]),
                "remaining_secs": str(phase["remaining_secs"]),
                "z_remaining": str(phase["z_remaining"]),
                "price_change_60s_bps": str(phase["price_change_60s_bps"]),
                "actual_up": "true",
                "snapshot_age_ms": str(phase["snapshot_age_ms"]),
            }
        )
    return rows


def trade(module, aggregate_id: int, timestamp_ms: int, price: float):
    return module.AggregateTrade(
        aggregate_id=aggregate_id,
        price=price,
        quantity=1.0,
        first_trade_id=aggregate_id,
        last_trade_id=aggregate_id,
        timestamp_ms=timestamp_ms,
        buyer_was_maker=False,
    )


def stable_klines(module, start: int):
    return [
        module.Kline(
            open_time_ms=start - 600_000 + index * 60_000,
            close_time_ms=start - 600_000 + (index + 1) * 60_000 - 1,
            close=99.0 + index * 0.1,
        )
        for index in range(10)
    ]


if __name__ == "__main__":
    unittest.main()
