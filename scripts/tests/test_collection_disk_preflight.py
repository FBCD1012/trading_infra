import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from scripts.lib.collection_disk_preflight import check


class DiskPreflight(unittest.TestCase):
    def test_uses_existing_ancestor_without_creating_output(self):
        with tempfile.TemporaryDirectory() as root:
            target = Path(root) / "a/b"
            self.assertGreater(check(target, 0), 0)
            self.assertFalse(target.exists())

    def test_reserve_boundary_uses_unprivileged_available_blocks(self):
        with patch("scripts.lib.collection_disk_preflight.os.statvfs",
                   return_value=SimpleNamespace(f_bavail=4, f_frsize=1024)):
            self.assertEqual(check("/tmp", 4096), 4096)
            with self.assertRaisesRegex(RuntimeError, "available_bytes=4096 required_bytes=4097"):
                check("/tmp", 4097)

    def test_probe_failure_and_invalid_reserve_fail_closed(self):
        with patch("scripts.lib.collection_disk_preflight.os.statvfs", side_effect=OSError("probe failed")):
            with self.assertRaises(OSError): check("/tmp", 0)
        for reserve in [-1, 2**64]:
            with self.assertRaises(ValueError): check("/tmp", reserve)
