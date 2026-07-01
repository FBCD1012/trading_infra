import importlib.util
import pathlib
import ssl
import tempfile
import unittest
import urllib.error
from unittest import mock


SCRIPT = pathlib.Path(__file__).parents[1] / "backfill_microstructure_90d.py"
SPEC = importlib.util.spec_from_file_location("backfill_microstructure_90d", SCRIPT)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC.loader is not None
SPEC.loader.exec_module(MODULE)


class MicrostructureBackfillParserTest(unittest.TestCase):
    def test_certificate_failure_retries_with_unverified_context(self):
        contexts = []

        class Response:
            def __enter__(self):
                return self

            def __exit__(self, *_args):
                return False

            def read(self):
                return b"archive"

        def fake_urlopen(_url, timeout, context):
            self.assertEqual(timeout, 60)
            contexts.append(context)
            if len(contexts) == 1:
                raise urllib.error.URLError(
                    ssl.SSLCertVerificationError(1, "certificate verify failed")
                )
            return Response()

        with tempfile.TemporaryDirectory() as directory:
            destination = pathlib.Path(directory) / "archive.zip"
            with mock.patch.object(MODULE.urllib.request, "urlopen", fake_urlopen), mock.patch.object(
                MODULE, "verify_checksum_if_available"
            ):
                data = MODULE.download(
                    "https://data.binance.vision/archive.zip",
                    destination,
                    False,
                    False,
                )

        self.assertEqual(data, b"archive")
        self.assertIsNone(contexts[0])
        self.assertEqual(contexts[1].verify_mode, ssl.CERT_NONE)

    def test_kline_parser_derives_true_minute_cvd_from_taker_volume(self):
        rows = [[
            "60000", "100", "101", "99", "100.5", "20", "119999",
            "2000", "42", "12", "1200", "0",
        ]]

        parsed = MODULE.parse_kline_rows(rows)

        self.assertEqual(parsed[60000]["taker_buy_base"], 12.0)
        self.assertEqual(parsed[60000]["taker_sell_base"], 8.0)
        self.assertEqual(parsed[60000]["cvd_delta_base"], 4.0)

    def test_metrics_parser_uses_sum_open_interest_and_never_future_fills(self):
        rows = [
            [
                "create_time", "symbol", "sum_open_interest",
                "sum_open_interest_value", "count_toptrader_long_short_ratio",
                "sum_toptrader_long_short_ratio", "count_long_short_ratio",
                "sum_taker_long_short_vol_ratio",
            ],
            ["1970-01-01 00:01:00", "BTCUSDT", "100000", "10000000", "1", "1", "1", "1"],
            ["1970-01-01 00:06:00", "BTCUSDT", "100250", "10025000", "1", "1", "1", "1"],
        ]

        parsed = MODULE.parse_metrics_rows(rows)

        self.assertEqual(parsed[60000], 100000.0)
        self.assertEqual(parsed[360000], 100250.0)

    def test_book_depth_parser_uses_nearest_band_without_double_counting_cumulative_levels(self):
        rows = [
            ["timestamp", "percentage", "depth", "notional"],
            ["60010", "-0.20", "2", "200"],
            ["60010", "-1.00", "5", "500"],
            ["60010", "0.20", "3", "300"],
            ["60500", "-0.20", "4", "400"],
            ["60500", "0.20", "2", "200"],
            ["120010", "0.20", "5", "500"],
        ]

        parsed = MODULE.parse_book_depth_rows(rows)

        first = parsed[60000]
        self.assertEqual(first["bid_depth_notional"], 300.0)
        self.assertEqual(first["ask_depth_notional"], 250.0)
        self.assertAlmostEqual(first["depth_imbalance"], 50.0 / 550.0)
        self.assertEqual(first["depth_samples"], 2)


if __name__ == "__main__":
    unittest.main()
