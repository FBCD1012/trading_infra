"""Read-only reserve check before any collection owner is replaced or started."""
import os
from pathlib import Path
import sys


def check(target, required):
    if required < 0 or required > 2**64 - 1:
        raise ValueError("invalid collection reserve")
    probe = Path(target).resolve()
    while not probe.exists():
        probe = probe.parent
    disk = os.statvfs(probe)
    available = disk.f_bavail * disk.f_frsize
    if available < required:
        raise RuntimeError(
            f"CONTINUOUS_COLLECTION_LOW_DISK available_bytes={available} "
            f"required_bytes={required} target={target} filesystem_probe={probe}; "
            "未启动或替换采集，未删除数据")
    return available


if __name__ == "__main__":
    try:
        if len(sys.argv) != 3:
            raise ValueError("expected output directory and reserve bytes")
        available = check(sys.argv[1], int(sys.argv[2]))
        print(f"[存储] 可用 {available / 2**30:.1f} GiB｜保护余量 {int(sys.argv[2]) / 2**30:.1f} GiB｜不自动删除")
    except (OSError, RuntimeError, ValueError) as error:
        print(f"[失败] 磁盘预检: {error}", file=sys.stderr)
        sys.exit(78)
