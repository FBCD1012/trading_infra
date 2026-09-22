"""Display-only timing regressions; never starts real services."""
import contextlib
import io
from pathlib import Path
import subprocess
import unittest

ROOT = Path(__file__).resolve().parents[2]


class FeedTimingDisplayTests(unittest.TestCase):
    def test_ruby_distinguishes_legacy_age_v2_measurements_and_unknown_version(self):
        source = (ROOT / "scripts/tail_strategy_analysis.sh").read_text()
        helpers = source[source.index("def digv"):source.index("ARGF.each_line")]
        checks = '''
legacy = {"total_latency_ms" => 1500}
v2 = {"total_latency_ms" => 20, "timing_v2" => {"schema_version" => "feed_timing.v2", "event_age_ms" => 4000}}
unknown = {"total_latency_ms" => 20, "timing_v2" => {"schema_version" => "unknown", "event_age_ms" => 4000}}
raise unless fmt_latency(legacy) == "age=1500ms,measured=-ms"
raise unless fmt_latency(v2) == "age=4000ms,measured=20ms"
raise unless fmt_latency(unknown) == "age=-ms,measured=-ms"
raise unless max_event_age({"agg_trade" => v2, "max_total_latency_ms" => 20}) == 4000
raise unless max_event_age({"agg_trade" => legacy, "max_total_latency_ms" => 1500}) == 1500
'''
        subprocess.run(["ruby", "-e", helpers + checks], check=True, capture_output=True)

    def test_service_panel_separates_age_from_measured_latency(self):
        source = (ROOT / "scripts/start_services.sh").read_text()
        panel = source[source.index("health = read_json(health_path)"):].split("\nPY", 1)[0]
        cases = [
            ({"total_latency_ms": 1500}, 1500, "event_age 1500ms", "measured_event_to_complete -ms"),
            ({"total_latency_ms": 20, "timing_v2": {"schema_version": "feed_timing.v2", "event_age_ms": 4000}}, 20, "event_age 4000ms", "measured_event_to_complete 20ms"),
            ({"total_latency_ms": None, "timing_v2": {"schema_version": "feed_timing.v2", "event_age_ms": None}}, None, "event_age -ms", "measured_event_to_complete -ms"),
        ]
        for feed, maximum, age_text, measured_text in cases:
            with self.subTest(feed=feed):
                snapshot = {"snapshot": {"latency": {"agg_trade": feed, "max_total_latency_ms": maximum}}}
                scope = {"health_path": "health", "snapshot_path": "snapshot", "read_json": lambda path: snapshot if path == "snapshot" else {}}
                output = io.StringIO()
                with contextlib.redirect_stdout(output):
                    exec(panel, scope)
                self.assertIn(age_text, output.getvalue())
                self.assertIn(measured_text, output.getvalue())


if __name__ == "__main__":
    unittest.main()
