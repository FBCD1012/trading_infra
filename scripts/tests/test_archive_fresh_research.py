import contextlib
import importlib.util
import hashlib
import io
import json
import tarfile
import tempfile
import unittest
from pathlib import Path


MODULE_PATH = Path(__file__).resolve().parents[1] / "archive_fresh_research.py"
SPEC = importlib.util.spec_from_file_location("archive_fresh_research", MODULE_PATH)
if SPEC is None or SPEC.loader is None:
    raise RuntimeError(f"cannot load archive module: {MODULE_PATH}")
archive_fresh_research = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(archive_fresh_research)


CONFIG = """
governance:
  state_path: artifacts/governance/fresh-state.json
research_outputs:
  ten_minute_pricing_report_template: artifacts/research_runs/ten_minute_{timestamp}.json.gz
  forward_edge_state_path: artifacts/research_runs/forward.state
polymarket:
  output_csv_path: logs/raw_poly_tape.csv
  resolved_assets_path: logs/raw_resolved.json
  latest_quotes_path: logs/raw_quotes.json
  research_context_csv_path: logs/poly_context.csv
cross_market_probability:
  signals_csv_path: logs/xpa.csv
  pending_path: logs/xpa_pending.json
settlement:
  database_path: logs/settlement.sqlite3
ten_minute_pricing:
  samples_path: logs/ten_samples.csv
  markouts_path: logs/ten_markouts.csv
  pending_path: logs/ten_pending.json
poly_two_leg_research:
  samples_path: logs/poly_samples.csv
  markouts_path: logs/poly_markouts.csv
  pending_path: logs/poly_pending.json
  markov_model_path: logs/poly_markov.json
  fusion_model_path: logs/poly_fusion.json
  governance:
    state_path: logs/poly_state.json
ten_minute_candidate_mining:
  state_path: logs/ten_state.json
  report_template: artifacts/research_runs/ten_candidates/candidate_{timestamp}.json
  fair_model_path: logs/ten_fair.json
microstructure_freeze:
  state_path: logs/frozen.json
  report_template: artifacts/research_runs/frozen/report_{timestamp}.json
alert:
  alpha_paper_settlement_csv_path: logs/alpha_paper.csv
  alpha_context_markouts_csv_path: logs/alpha_context.csv
  alpha_event_liquidity_tape_csv_path: logs/alpha_event_tape.csv
  alpha_event_liquidity_summary_csv_path: logs/alpha_event_summary.csv
  microstructure_state_samples_csv_path: logs/micro_samples.csv
  microstructure_markouts_csv_path: logs/micro_markouts.csv
  depth_delta_tape_csv_path: logs/raw_depth_tape.csv
  decision_log_path: logs/decisions.jsonl
  liquidity_readiness_log_path: logs/liquidity_readiness.jsonl
"""


class InventoryTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name)
        self.config_path = self.root / "config.yaml"
        self.config_path.write_text(CONFIG, encoding="utf-8")
        self.archive_root = self.root / "artifacts/runtime_resets"

    def tearDown(self):
        self.temp.cleanup()

    def create(self, relative_path: str, content: bytes = b"research") -> None:
        path = self.root / relative_path
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content)

    def inventory(self):
        resolved_root = self.root.resolve()
        return {
            path.relative_to(resolved_root).as_posix()
            for path in archive_fresh_research.build_inventory(
                self.root, self.config_path, self.archive_root
            )
        }

    def test_inventory_contains_formal_generation_files_and_companions(self):
        expected = {
            "artifacts/governance/fresh-state.json",
            "artifacts/research_runs/forward.state",
            "artifacts/research_runs/ten_minute_20260729.json.gz",
            "artifacts/research_runs/ten_candidates/candidate_20260729.json",
            "artifacts/research_runs/frozen/report_20260729.json",
            "logs/settlement.sqlite3",
            "logs/settlement.sqlite3-wal",
            "logs/settlement.sqlite3-shm",
            "logs/ten_samples.csv",
            "logs/ten_samples.csv.1.gz",
            "logs/ten_markouts.csv",
            "logs/ten_pending.json",
            "logs/poly_samples.csv",
            "logs/poly_markouts.csv",
            "logs/poly_pending.json",
            "logs/poly_markov.json",
            "logs/poly_fusion.json",
            "logs/poly_state.json",
            "logs/xpa.csv",
            "logs/xpa_pending.json",
            "logs/alpha_context.csv",
            "logs/alpha_context.csv.pending.json",
            "logs/alpha_paper.csv",
            "logs/alpha_paper.csv.pending.json",
            "logs/alpha_event_tape.csv",
            "logs/alpha_event_summary.csv",
            "logs/micro_samples.csv",
            "logs/micro_markouts.csv",
            "logs/micro_markouts.csv.pending.json",
            "logs/frozen.json",
            "logs/ten_state.json",
            "logs/ten_fair.json",
            "logs/poly_context.csv",
        }
        for relative_path in expected:
            self.create(relative_path, relative_path.encode("utf-8"))

        inventory = self.inventory()

        self.assertEqual(inventory, expected)

    def test_inventory_excludes_raw_feed_and_operational_audit_files(self):
        excluded = {
            "logs/raw_poly_tape.csv",
            "logs/raw_resolved.json",
            "logs/raw_quotes.json",
            "logs/raw_depth_tape.csv",
            "logs/decisions.jsonl",
            "logs/liquidity_readiness.jsonl",
            "logs/replay/raw/events.jsonl",
            "artifacts/slo/status.json",
            "logs/unrelated.csv",
        }
        for relative_path in excluded:
            self.create(relative_path)
        self.create("logs/ten_samples.csv")

        inventory = self.inventory()

        self.assertEqual(inventory, {"logs/ten_samples.csv"})
        self.assertTrue(inventory.isdisjoint(excluded))

    def test_missing_yaml_fields_use_project_defaults(self):
        self.config_path.write_text("ten_minute_pricing:\n  enabled: true\n", encoding="utf-8")
        defaults = {
            "logs/alpha_context_markouts_v3.csv",
            "logs/alpha_context_markouts_v3.csv.pending.json",
            "logs/alpha_paper_settlements_microstructure_v3.csv",
            "logs/alpha_paper_settlements_microstructure_v3.csv.pending.json",
            "logs/microstructure_state_samples_v3.csv",
            "logs/microstructure_markouts_v3.csv",
            "logs/microstructure_markouts_v3.csv.pending.json",
            "logs/ten_minute_pricing_samples_v4.csv",
            "logs/ten_minute_pricing_markouts_v4.csv",
            "logs/ten_minute_pricing_pending_v4.json",
        }
        for relative_path in defaults:
            self.create(relative_path)

        self.assertTrue(defaults.issubset(self.inventory()))

    def test_inventory_rejects_configured_path_outside_repository(self):
        self.config_path.write_text(
            CONFIG.replace("logs/ten_samples.csv", "../outside.csv"),
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "escapes repository"):
            archive_fresh_research.build_inventory(
                self.root, self.config_path, self.archive_root
            )

    def test_inventory_rejects_non_scalar_path_configuration(self):
        self.config_path.write_text(
            "ten_minute_pricing:\n  samples_path: [logs/a.csv, logs/b.csv]\n",
            encoding="utf-8",
        )
        with self.assertRaisesRegex(ValueError, "scalar path"):
            archive_fresh_research.build_inventory(
                self.root, self.config_path, self.archive_root
            )

    def test_inventory_rejects_directory_and_symlink_sources(self):
        configured = self.root / "logs/ten_samples.csv"
        configured.mkdir(parents=True)
        with self.assertRaisesRegex(ValueError, "regular file"):
            archive_fresh_research.build_inventory(
                self.root, self.config_path, self.archive_root
            )
        configured.rmdir()

        target = self.root / "logs/source.csv"
        target.write_bytes(b"source")
        configured.symlink_to(target)
        with self.assertRaisesRegex(ValueError, "symlink"):
            archive_fresh_research.build_inventory(
                self.root, self.config_path, self.archive_root
            )

    def test_inventory_deduplicates_canonical_paths(self):
        self.config_path.write_text(
            CONFIG.replace("logs/ten_markouts.csv", "logs/../logs/ten_samples.csv"),
            encoding="utf-8",
        )
        self.create("logs/ten_samples.csv")
        inventory = self.inventory()
        self.assertEqual(
            [path for path in inventory if path == "logs/ten_samples.csv"],
            ["logs/ten_samples.csv"],
        )


class ArchiveTransactionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name).resolve()
        self.config_path = self.root / "config.yaml"
        self.config_path.write_text(CONFIG, encoding="utf-8")
        self.archive_root = self.root / "artifacts/runtime_resets"
        self.sources = {
            "logs/ten_samples.csv": b"sample-a\n",
            "logs/ten_samples.csv.1.gz": b"rotated-sample",
            "logs/settlement.sqlite3": b"sqlite-generation",
            "logs/settlement.sqlite3-wal": b"wal-generation",
            "artifacts/research_runs/ten_minute_20260729.json.gz": b"report",
        }
        for relative, content in self.sources.items():
            path = self.root / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(content)

    def tearDown(self):
        self.temp.cleanup()

    @staticmethod
    def sha256_bytes(content: bytes) -> str:
        return hashlib.sha256(content).hexdigest()

    def test_successful_archive_is_verified_and_keeps_moved_originals(self):
        result = archive_fresh_research.archive_generation(
            self.root,
            self.config_path,
            self.archive_root,
            run_id="generation-test",
            detected_processes=[],
        )

        run_path = self.archive_root / "generation-test"
        self.assertEqual(Path(result["archive_path"]), run_path)
        manifest = json.loads((run_path / "manifest.json").read_text(encoding="utf-8"))
        records = {record["source"]: record for record in manifest["files"]}
        self.assertEqual(set(records), set(self.sources))

        for relative, content in self.sources.items():
            self.assertFalse((self.root / relative).exists())
            moved = run_path / "files" / relative
            self.assertEqual(moved.read_bytes(), content)
            self.assertEqual(records[relative]["size"], len(content))
            self.assertIsInstance(records[relative]["mtime_ns"], int)
            self.assertEqual(records[relative]["sha256"], self.sha256_bytes(content))

        event = json.loads((run_path / "archive-event.json").read_text(encoding="utf-8"))
        self.assertEqual(event["generation_id"], "generation-test")
        self.assertEqual(
            event["config_sha256"],
            self.sha256_bytes(self.config_path.read_bytes()),
        )
        self.assertEqual(event["status"], "verified")

        tar_path = run_path / "research-generation.tar.gz"
        tar_hash_path = run_path / "research-generation.tar.gz.sha256"
        self.assertTrue(tar_path.is_file())
        self.assertEqual(tar_path.read_bytes()[8], 4, "gzip should use the fastest level")
        self.assertEqual(
            tar_hash_path.read_text(encoding="utf-8").split()[0],
            self.sha256_bytes(tar_path.read_bytes()),
        )
        with tarfile.open(tar_path, "r:gz") as archive:
            names = set(archive.getnames())
            expected = {f"files/{relative}" for relative in self.sources}
            expected.update({"manifest.json", "archive-event.json"})
            self.assertEqual(names, expected)
            for relative, content in self.sources.items():
                extracted = archive.extractfile(f"files/{relative}")
                self.assertIsNotNone(extracted)
                self.assertEqual(extracted.read(), content)

        # Verification must not discard the byte-identical, uncompressed originals.
        for relative in self.sources:
            self.assertTrue((run_path / "files" / relative).is_file())

    def test_failure_after_move_rolls_back_every_source(self):
        def fail_after_first_move(move_count, _source, _destination):
            if move_count == 1:
                raise RuntimeError("injected archive failure")

        with self.assertRaisesRegex(RuntimeError, "injected archive failure"):
            archive_fresh_research.archive_generation(
                self.root,
                self.config_path,
                self.archive_root,
                run_id="generation-failure",
                failure_hook=fail_after_first_move,
                detected_processes=[],
            )

        for relative, content in self.sources.items():
            self.assertEqual((self.root / relative).read_bytes(), content)
        run_path = self.archive_root / "generation-failure"
        self.assertFalse((run_path / "archive-event.json").exists())

    def test_archive_refuses_detected_project_writer_before_creating_run(self):
        detected = [
            {
                "pid": 4242,
                "command": "bash scripts/start_all_strategy_research.sh",
                "cwd": str(self.root),
            }
        ]
        with self.assertRaisesRegex(RuntimeError, "4242.*start_all_strategy_research"):
            archive_fresh_research.archive_generation(
                self.root,
                self.config_path,
                self.archive_root,
                run_id="generation-busy",
                detected_processes=detected,
            )
        self.assertFalse((self.archive_root / "generation-busy").exists())

        plan = archive_fresh_research.plan_generation(
            self.root,
            self.config_path,
            self.archive_root,
            run_id="generation-busy-preview",
        )
        self.assertEqual(set(plan["inventory"]), set(self.sources))
        self.assertFalse((self.archive_root / "generation-busy-preview").exists())

    def test_plan_only_is_read_only_and_matches_frozen_inventory(self):
        expected = set(self.sources)
        plan = archive_fresh_research.plan_generation(
            self.root,
            self.config_path,
            self.archive_root,
            run_id="generation-plan",
        )

        self.assertEqual(set(plan["inventory"]), expected)
        self.assertEqual(plan["file_count"], len(expected))
        self.assertEqual(plan["total_bytes"], sum(map(len, self.sources.values())))
        self.assertFalse((self.archive_root / "generation-plan").exists())
        for relative, content in self.sources.items():
            self.assertEqual((self.root / relative).read_bytes(), content)

    def test_cli_interrupt_during_compression_is_clean_and_rolls_back(self):
        def interrupt_after_first_member(member_index, _member_count, _record):
            if member_index == 1:
                raise KeyboardInterrupt

        stdout = io.StringIO()
        stderr = io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            exit_code = archive_fresh_research.main(
                [
                    "--root",
                    str(self.root),
                    "--config",
                    str(self.config_path),
                    "--archive-root",
                    str(self.archive_root),
                    "--run-id",
                    "generation-interrupted",
                ],
                detected_processes=[],
                archive_hook=interrupt_after_first_member,
            )

        self.assertEqual(exit_code, 130)
        self.assertIn("archive interrupted; original files restored", stderr.getvalue())
        self.assertNotIn("Traceback", stderr.getvalue())
        run_path = self.archive_root / "generation-interrupted"
        self.assertFalse((run_path / "research-generation.tar.gz").exists())
        self.assertFalse((run_path / "research-generation.tar.gz.partial").exists())
        self.assertFalse((run_path / "archive-event.json").exists())
        for relative, content in self.sources.items():
            self.assertEqual((self.root / relative).read_bytes(), content)

    def test_tty_archive_progress_reuses_one_terminal_line(self):
        class TtyBuffer(io.StringIO):
            def isatty(self):
                return True

        stream = TtyBuffer()
        archive_fresh_research._print_archive_progress(
            1, 104, 0, "artifacts/research_runs/first.json", stream
        )
        archive_fresh_research._print_archive_progress(
            104, 104, 100, "logs/ten_minute_pricing_samples_v4.csv", stream
        )

        output = stream.getvalue()
        self.assertEqual(output.count("\n"), 1)
        self.assertEqual(output.count("\r\033[2K"), 2)
        self.assertIn("  0%   1/104", output)
        self.assertIn("100% 104/104", output)

    def test_generation_id_cannot_escape_archive_root(self):
        with self.assertRaisesRegex(ValueError, "generation id"):
            archive_fresh_research.archive_generation(
                self.root,
                self.config_path,
                self.archive_root,
                run_id="../outside",
                detected_processes=[],
            )
        self.assertFalse((self.archive_root.parent / "outside").exists())

    def test_archive_root_must_remain_inside_repository(self):
        outside = self.root.parent / f"{self.root.name}-outside-archive"
        with self.assertRaisesRegex(ValueError, "archive root"):
            archive_fresh_research.plan_generation(
                self.root,
                self.config_path,
                outside,
                run_id="generation-outside",
            )
        self.assertFalse(outside.exists())


if __name__ == "__main__":
    unittest.main()
