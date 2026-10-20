#!/usr/bin/env python3
"""Exec a persistent service without its caller's locks; keep PID and stdio.

macOS/Linux /dev/fd enumerates the actual open descriptors, including descriptors
above a subsequently lowered RLIMIT_NOFILE. Enumeration failure is fatal: never
silently launch a machine-wide daemon with inherited coordinator leases.
"""
import errno
import os
import sys


def main():
    if len(sys.argv) < 2 or not os.path.isabs(sys.argv[1]):
        raise SystemExit("exec_clean_fds requires an absolute executable path")
    descriptors = [int(name) for name in os.listdir("/dev/fd") if name.isdecimal()]
    for fd in descriptors:
        if fd <= 2:
            continue
        try:
            os.close(fd)
        except OSError as error:
            # The enumeration directory descriptor itself may already be closed.
            if error.errno != errno.EBADF:
                raise
    os.execv(sys.argv[1], sys.argv[1:])


if __name__ == "__main__":
    main()
