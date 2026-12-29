#!/usr/bin/env python3
"""Compare two sets of parser output over every issue of the manifest (PARITY.md).
usage: parity.py A B [--data DIR] [--stages extract,lines,groups,pages,parse] [--show N]
A and B are folders written by reference.py. Numbers that place things on the page may differ by 0.1 pt; all
else must be equal. The first differences of each issue and stage are shown, except for held-out data (the pages
pages.json marks so, and every page of a paper with none for tuning), which is only counted.
Exit 1 when anything differs or a file is missing."""
import argparse
import json
import os
import pathlib
import sys

STAGES = ("extract", "lines", "groups", "pages", "parse")
TOLERANCE_PT = 0.1
# the dumps are in the parser's units (points x 1.5), parse.json in points
TOLERANCE = dict(extract=TOLERANCE_PT * 1.5, lines=TOLERANCE_PT * 1.5, groups=TOLERANCE_PT * 1.5, pages=TOLERANCE_PT * 1.5,
                 parse=TOLERANCE_PT)
# keys whose numbers place things on the page (also inside lists under them); elsewhere numbers must be equal
GEOMETRY = frozenset("box x y w h width height crop images shapes hrules vrules colw end".split())
ABSENT = type("Absent", (), {"__repr__": lambda self: "(absent)"})()


def differences(a, b, tol, path="", geometry=False):
    """Yield (path, value in a, value in b) wherever the two differ."""
    if isinstance(a, dict) and isinstance(b, dict):
        for key in list(a) + [k for k in b if k not in a]:
            where = f"{path}.{key}" if path else str(key)
            if key not in a or key not in b:
                yield where, a.get(key, ABSENT), b.get(key, ABSENT)
            else:
                yield from differences(a[key], b[key], tol, where, key in GEOMETRY)
    elif isinstance(a, list) and isinstance(b, list):
        for i, (x, y) in enumerate(zip(a, b)):
            yield from differences(x, y, tol, f"{path}[{i}]", geometry)
        if len(a) != len(b):
            yield f"{path}.length", len(a), len(b)
    elif type(a) in (int, float) and type(b) in (int, float):
        if abs(a - b) > (tol + 1e-9 if geometry else 0):
            yield path, a, b
    elif type(a) is not type(b) or a != b:
        yield path, a, b


def by_key(items, key):
    return {item[key]: item for item in items}


def split_document(stage, a, b):
    """The two documents as parts that each belong to known pages: yields (label, part of a, part of b, pages).
    pages is None for what is learnt from the whole issue, () for a part no page can be named for."""
    rest_a = {k: v for k, v in a.items() if k not in ("pages", "articles")}
    rest_b = {k: v for k, v in b.items() if k not in ("pages", "articles")}
    yield "", rest_a, rest_b, None
    pages_a, pages_b = by_key(a.get("pages", []), "page"), by_key(b.get("pages", []), "page")
    for n in sorted(set(pages_a) | set(pages_b)):
        yield f"page {n} ", pages_a.get(n, ABSENT), pages_b.get(n, ABSENT), (n,)
    if stage != "parse":
        return
    on = {}  # article id -> the pages it has blocks on, in either document
    for document in (a, b):
        for page in document.get("pages", []):
            for block in page["blocks"]:
                on.setdefault(block.get("article"), set()).add(page["page"])
    arts_a, arts_b = a.get("articles", []), b.get("articles", [])
    for i in range(max(len(arts_a), len(arts_b))):
        x = arts_a[i] if i < len(arts_a) else ABSENT
        y = arts_b[i] if i < len(arts_b) else ABSENT
        ids = {art["id"] for art in (x, y) if art is not ABSENT}
        yield f"articles[{i}] ", x, y, tuple(sorted(set().union(*(on.get(k, set()) for k in ids))))


def short(value, around=0):
    text = repr(value)
    start = max(0, around - 30)
    cut = text[start:start + 80]
    return ("..." if start else "") + cut + ("..." if len(text) > start + 80 else "")


def shown_values(a, b):
    """Both values, long strings cut to the neighbourhood of the first difference."""
    at = 0
    if isinstance(a, str) and isinstance(b, str):
        at = next((i for i, (x, y) in enumerate(zip(a, b)) if x != y), min(len(a), len(b)))
    return f"{short(a, at)} != {short(b, at)}"


def held_out(listed):
    """-> (held-out (paper, date, page), papers with no tune page, every page of which is held out)"""
    pages = {(p["paper"], p["date"], p["page"]) for p in listed if p["split"] == "holdout"}
    unseen = {p["paper"] for p in listed} - {p["paper"] for p in listed if p["split"] == "tune"}
    return pages, unseen


class Report:
    def __init__(self, show=3):
        self.show, self.total, self.lines = show, 0, []
        self.stage = {}          # stage -> differences
        self.hidden = {}         # stage -> [differences, set of (issue, page)]
        self.compared = {}       # stage -> issues present on both sides

    def add(self, stage, count=1):
        self.total += count
        self.stage[stage] = self.stage.get(stage, 0) + count


def compare(stage, a, b, paper, date, secret, report):
    """Add one issue's differences at one stage to report. secret: held_out(pages.json)."""
    pages, unseen = secret
    hidden_in_issue = any((p, d) == (paper, date) for p, d, _ in pages)
    printed = 0
    for label, x, y, on in split_document(stage, a, b):
        if paper in unseen:
            hide = True
        elif on is None:
            hide = False
        else:  # a part with no page to its name is shown only where the whole issue may be
            hide = any((paper, date, n) in pages for n in on) if on else hidden_in_issue
        for path, va, vb in differences(x, y, TOLERANCE[stage]):
            report.add(stage)
            if hide:
                count = report.hidden.setdefault(stage, [0, set()])
                count[0] += 1
                count[1].update((paper, date, n) for n in on or ())
            elif printed < report.show:
                printed += 1
                report.lines.append(f"  {paper}/{date} {stage} {label}{path}: {shown_values(va, vb)}")


def run(a, b, data, stages=STAGES, show=3):
    a, b, data = pathlib.Path(a), pathlib.Path(b), pathlib.Path(data)
    manifest = json.loads((data / "manifest.json").read_text())
    secret = held_out(json.loads((data / "pages.json").read_text()))
    report = Report(show)
    for issue in manifest:
        paper, date = issue["paper"], issue["date"]
        for stage in stages:
            found = []
            for root in (a, b):
                try:
                    with open(root / paper / date / f"{stage}.json", encoding="utf-8") as f:
                        found.append(json.load(f))
                except (OSError, ValueError, RecursionError):
                    report.add(stage)
                    report.lines.append(f"  {paper}/{date} {stage}: missing or unreadable in {root}")
            if len(found) != 2:
                continue
            report.compared[stage] = report.compared.get(stage, 0) + 1
            try:
                compare(stage, *found, paper, date, secret, report)
            except (KeyError, TypeError, AttributeError) as e:  # the message could quote a held-out page
                report.add(stage)
                report.lines.append(f"  {paper}/{date} {stage}: not in the documented format ({type(e).__name__})")
    return report, len(manifest)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("a")
    ap.add_argument("b")
    ap.add_argument("--data", default=os.environ.get("NEWS_DATA"), help="default $NEWS_DATA")
    ap.add_argument("--stages", default=",".join(STAGES), help="of " + ",".join(STAGES))
    ap.add_argument("--show", type=int, default=3, help="differences shown per issue and stage")
    args = ap.parse_args()
    if not args.data:
        ap.error("set NEWS_DATA or give --data")
    stages = args.stages.split(",")
    if not set(stages) <= set(STAGES):
        ap.error(f"--stages takes {','.join(STAGES)}")
    report, issues = run(args.a, args.b, args.data, stages, args.show)
    for line in report.lines:
        print(line)
    for stage in stages:
        held, where = report.hidden.get(stage, (0, set()))
        note = f", {held} of them in held-out data ({len(where)} pages)" if held else ""
        print(f"{stage}: {report.compared.get(stage, 0)} of {issues} issues compared, "
              f"{report.stage.get(stage, 0)} differences{note}")
    print(f"total differences: {report.total}")
    sys.exit(1 if report.total else 0)


if __name__ == "__main__":
    main()
