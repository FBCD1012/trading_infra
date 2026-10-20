"""Read-only readiness check; an old or unrelated report is never readiness."""
import json
from pathlib import Path
import subprocess
import sys
import time


def ready(path, owner):
    try:
        if Path(path).stat().st_size > 2 * 1024 * 1024:
            return False
        report = json.loads(Path(path).read_text())
        now = int(time.time() * 1000)
        updated = report["updated_at_ms"]
        if (report.get("schema_version") != "continuous_depth_collection.v2"
                or report.get("progress_protocol") != "training_sample_progress.v1"
                or report.get("runtime_status") == "STOPPED"
                or not isinstance(updated, int) or not 0 <= now - updated <= 30000):
            return False
        pid = report["collector_pid"]
        if type(pid) is not int or pid <= 1:
            return False
        for _ in range(32):
            if pid == owner:
                return True
            parent = subprocess.run(["ps", "-o", "ppid=", "-p", str(pid)],
                                    text=True, capture_output=True, timeout=2, check=False)
            if parent.returncode != 0:
                return False
            pid = int(parent.stdout.strip())
            if pid <= 1:
                return False
    except (OSError, ValueError, KeyError, TypeError, subprocess.TimeoutExpired):
        pass
    return False


if __name__ == "__main__":
    sys.exit(0 if ready(sys.argv[1], int(sys.argv[2])) else 1)
