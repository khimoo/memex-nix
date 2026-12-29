"""Merge two immutable inputs for a file synchronizer."""

import argparse
from pathlib import Path
import sys

from inkstate import exchange


def main():
    parser = argparse.ArgumentParser(prog="merge-ink")
    for name in ("left", "right", "output"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    copies = [args.left.read_bytes(), args.right.read_bytes()]

    def write(side, expected, data):
        copies[side] = data

    exchange(*copies, write)
    with args.output.open("xb") as output:
        output.write(copies[0])


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        sys.exit(str(error))
