import pathlib
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[2]


class AnalysisIsolationTests(unittest.TestCase):
    def test_dashboard_reads_checked_wall_snapshot(self):
        source = (ROOT / "crates/trading-runtime/src/liquidity/runtime.rs").read_text()
        watch = source.split("async fn run_text_watch", 1)[1].split("async fn run_wall_v2", 1)[0]
        self.assertNotIn("wall_rx.borrow()", watch)
        self.assertNotIn("wall_rx.borrow_and_update().clone()", watch)
        self.assertGreaterEqual(watch.count("handle.latest_wall_v2_snapshot()"), 2)

    def test_driver_dispatches_full_book_computation(self):
        source = (ROOT / "crates/trading-runtime/src/liquidity_driver.rs").read_text()
        loop = source.split("let driver_task = tokio::spawn", 1)[1].split("fn wall_v2_api_snapshot", 1)[0]
        self.assertNotIn(".observe_depth(", loop)
        self.assertNotIn("build_depth_delta_tape_rows(", loop)
        self.assertIn("analysis_worker.offer_tagged(true", loop)
        self.assertIn("TaskKind::Depth", loop)
        self.assertIn("analysis_worker.shutdown()", loop)

    def test_wall_delivery_is_not_on_computation_worker(self):
        source = (ROOT / "crates/trading-runtime/src/liquidity_depth_analysis.rs").read_text()
        self.assertIn("self.publisher.enqueue(", source)
        self.assertIn("self.publisher.shutdown()", source)
        self.assertNotIn("project_lifecycle_events", source)
        self.assertNotIn("snapshot_tx.send_replace", source)
        publisher = (ROOT / "crates/trading-runtime/src/liquidity_wall_publication.rs").read_text()
        self.assertIn('"liquidity-publication"', publisher)
        self.assertIn("project_lifecycle_events", publisher)
        self.assertIn("self.snapshot_tx.send_replace", publisher)


if __name__ == "__main__":
    unittest.main()
