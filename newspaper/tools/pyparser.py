#!/usr/bin/env python3
"""The Python parser behind the command of PARITY.md, safe to run with python3 -I from any directory.
usage: python3 -I tools/pyparser.py PDF --profile NAME [--pages 1,3] [--model TIER] [--dump DIR] -o OUT.json"""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from newsparse.__main__ import main  # noqa: E402

if __name__ == "__main__":
    main(["parse", *sys.argv[1:]])
