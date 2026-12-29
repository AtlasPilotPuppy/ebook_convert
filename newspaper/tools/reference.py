#!/usr/bin/env python3
"""Parse every issue of the manifest with one parser and keep its output and stage dumps, for parity.py.
usage: reference.py OUT [--parser-cmd CMD] [--data DIR] [--jobs N]
OUT/<paper>/<date>/ gets extract.json, lines.json, groups.json, pages.json and parse.json; OUT/meta.json says what made them.
The default command is the Python parser here. The output quotes the papers: OUT must be outside the repository."""
import argparse
import concurrent.futures
import hashlib
import json
import os
import pathlib
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parent  # newspaper/
sys.path[:0] = [str(ROOT), str(HERE)]

import parsercmd  # noqa: E402
from newsparse import profile  # noqa: E402

FILES = ("extract.json", "lines.json", "groups.json", "pages.json", "parse.json", "stderr.log")


def issues(data):
    """The manifest's issues, each with the folder its output goes in."""
    out = []
    for i in json.loads((pathlib.Path(data) / "manifest.json").read_text()):
        out.append(dict(i, name=f"{i['paper']}/{i['date']}"))
    if len({i["name"] for i in out}) != len(out):
        raise ValueError("two issues of one paper and date in the manifest")
    return out


def one(cmd, issue, out):
    """-> (name, what went wrong or None, seconds)"""
    where = out / issue["name"]
    where.mkdir(parents=True, exist_ok=True)
    for name in FILES:  # nothing from an earlier run may pass for this one's
        (where / name).unlink(missing_ok=True)
    started, wrong, log = time.monotonic(), None, ""
    try:
        args = parsercmd.command(cmd, issue["pdf"], profile.find(issue["paper"]).resolve(), where / "parse.json",
                                 dump=where)
        code, _, err = parsercmd.execute(args)
        if code:
            wrong, log = f"exit {code}", err
    except (parsercmd.Failed, FileNotFoundError) as e:
        wrong, log = str(e), getattr(e, "stderr", "")
    if wrong:
        (where / "stderr.log").write_text(log, encoding="utf-8")  # may quote the paper: not printed
    return issue["name"], wrong, time.monotonic() - started


def first_line(args):
    try:
        r = subprocess.run(args, capture_output=True, text=True, timeout=30)
    except (OSError, subprocess.TimeoutExpired):
        return None
    lines = (r.stdout or r.stderr).strip().splitlines()
    return lines[0] if lines else None


def sources():
    """Hashes of the parser and profiles, so that a reference can be told from a stale one."""
    found = sorted(ROOT.glob("newsparse/*.py")) + [profile.find(p.stem) for p in sorted(ROOT.glob("profiles/*.toml"))]
    return {f"{p.parent.name}/{p.name}": hashlib.sha256(p.read_bytes()).hexdigest()[:16] for p in found}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("out", type=pathlib.Path)
    ap.add_argument("--parser-cmd", metavar="CMD", default=parsercmd.PYTHON)
    ap.add_argument("--data", default=os.environ.get("NEWS_DATA"), help="default $NEWS_DATA")
    ap.add_argument("--jobs", type=int, default=3, help="issues parsed at once")
    args = ap.parse_args()
    if not args.data:
        ap.error("set NEWS_DATA or give --data")
    out = args.out.resolve()
    if out.is_relative_to(ROOT.parent):
        ap.error("the output quotes the papers: choose a folder outside the repository")
    listed = issues(args.data)
    failed, times = {}, {}
    with concurrent.futures.ThreadPoolExecutor(max(1, args.jobs)) as pool:
        jobs = [pool.submit(one, args.parser_cmd, i, out) for i in listed]
        for done in concurrent.futures.as_completed(jobs):
            name, wrong, seconds = done.result()
            times[name] = round(seconds, 1)
            if wrong:
                failed[name] = wrong
            print(f"{name}: {wrong or 'ok'} ({seconds:.1f}s)", file=sys.stderr)
    meta = dict(parser_cmd=args.parser_cmd, git_head=first_line(["git", "-C", str(ROOT), "rev-parse", "HEAD"]),
                poppler=first_line(["pdftohtml", "-v"]), python=sys.version.split()[0], sources=sources(),
                issues=len(listed), failed=failed, seconds=dict(sorted(times.items())))
    (out / "meta.json").write_text(json.dumps(meta, indent=1) + "\n")
    print(f"{len(listed) - len(failed)} of {len(listed)} issues written to {out}")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
