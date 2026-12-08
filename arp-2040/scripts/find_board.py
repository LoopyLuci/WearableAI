"""Find the Nano RP2040 Connect on this machine (USB VID 0x2341, PID 0x005E).

Prints the serial port name, or nothing and exits 1 if no board is attached. With --github-output
it also appends `port=<name>` and `found=true|false` to the file named by $GITHUB_OUTPUT and always
exits 0, so a workflow can skip its hardware steps cleanly instead of failing.
"""
from __future__ import annotations

import argparse
import os
import sys

VID, PID = 0x2341, 0x005E


def find_ports(ports) -> list[str]:
    """Device names of attached boards from an iterable of pyserial ListPortInfo-like objects."""
    return sorted(p.device for p in ports if getattr(p, "vid", None) == VID and getattr(p, "pid", None) == PID)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--github-output", action="store_true")
    args = ap.parse_args(argv)
    try:
        from serial.tools import list_ports
        found = find_ports(list_ports.comports())
    except ImportError:
        found = []
    if args.github_output:
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as fh:
            fh.write(f"found={'true' if found else 'false'}\nport={found[0] if found else ''}\n")
        return 0
    if not found:
        return 1
    print(found[0])
    return 0


if __name__ == "__main__":
    sys.exit(main())
