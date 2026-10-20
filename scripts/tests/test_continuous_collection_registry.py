import json
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/lib/continuous_collection_registry.py"


def report(path: Path, settled: int) -> bytes:
    payload = {
        "schema_version": "continuous_depth_collection.v2",
        "progress_protocol": "training_sample_progress.v1",
        "actionable": False,
        "updated_at_ms": 1,
        "runtime_status": "STOPPED",
        "training_progress": {
            "trade": {"settled": settled, "pending": 0, "rejected": 0, "flat": 0, "unavailable": 0},
            "continuous": {"settled": settled, "pending": 0, "rejected": 0, "flat": 0, "unavailable": 0},
        },
    }
    data = json.dumps(payload, sort_keys=True).encode()
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    return data


class ContinuousCollectionRegistry(unittest.TestCase):
    def test_registers_current_legacy_and_valid_generations_without_rewriting_reports(self):
        with tempfile.TemporaryDirectory(prefix="continuous-registry-") as tmp:
            root = Path(tmp)
            generation_root = root / "generations"
            legacy = root / "legacy/continuous_depth/report.json"
            prior = generation_root / "prior/continuous_depth/report.json"
            current = generation_root / "current/continuous_depth/report.json"
            legacy_bytes = report(legacy, 10)
            prior_bytes = report(prior, 20)
            current_bytes = report(current, 3)
            incompatible = generation_root / "bad/continuous_depth/report.json"
            incompatible.parent.mkdir(parents=True)
            incompatible.write_text('{"schema_version":"wrong"}')
            registry = root / "registry.json"

            result = subprocess.run(
                [
                    "python3",
                    str(SCRIPT),
                    "write",
                    "--registry",
                    str(registry),
                    "--current-report",
                    str(current),
                    "--generation-root",
                    str(generation_root),
                    "--legacy-report",
                    str(legacy),
                ],
                capture_output=True,
                text=True,
            )
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            body = json.loads(registry.read_text())
            self.assertEqual(body["schema_version"], "continuous_collection_registry.v1")
            self.assertFalse(body["actionable"])
            self.assertEqual(Path(body["current_report"]), current.resolve())
            self.assertEqual(
                {Path(value) for value in body["reports"]},
                {legacy.resolve(), prior.resolve(), current.resolve()},
            )
            self.assertEqual(legacy.read_bytes(), legacy_bytes)
            self.assertEqual(prior.read_bytes(), prior_bytes)
            self.assertEqual(current.read_bytes(), current_bytes)
            self.assertFalse(any(registry.parent.glob(".*.tmp")))

            again = subprocess.run(result.args, capture_output=True, text=True)
            self.assertEqual(again.returncode, 0, again.stdout + again.stderr)
            self.assertEqual(json.loads(registry.read_text())["reports"], body["reports"])


if __name__ == "__main__":
    unittest.main()
