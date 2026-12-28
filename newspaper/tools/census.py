#!/usr/bin/env python3
"""What typefaces does an issue use, how much, where, and what do they say?
The evidence a model (or a person) needs to draft a publication profile.
usage: census.py PDF [pages]   (default 12 pages). The output quotes the paper: keep it out of the repository."""
import collections
import pathlib
import re
import statistics
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from newsparse import extract

POINTER = re.compile(r"(?i)\bcontinued\b|\bturn to\b|\bsee\b.{0,30}\bpage\b|\bfrom (page|[A-Z]\\d)|[→»]|^\s*see\b|\bon [A-Z]\d{1,2}\s*$")


def load(pdf, pages=12):
    """The first pages of an issue, extracted."""
    doc = extract.Document(pdf)
    return extract.Document(pdf, doc.numbers[:pages]).load()


def census(loaded):
    styles = collections.defaultdict(lambda: dict(lines=0, chars=0, widths=[], bold=0, pages=set(), samples=[]))
    for page in loaded:
        for r in page.runs:
            text = r.text.strip()
            s = styles[r.fam, r.size]
            s["lines"] += 1
            s["chars"] += len(text)
            s["widths"].append(r.w)
            s["bold"] += r.bold
            s["pages"].add(page.num)
            if len(text) > 3 and len(s["samples"]) < 3 and (not s["samples"] or s["lines"] % 17 == 0):
                s["samples"].append(text[:60])
    return styles


def table(styles, rows=50):
    total = sum(s["chars"] for s in styles.values()) or 1
    out = ["family | size | lines | share of text | median line width | pages | samples"]
    for (fam, size), s in sorted(styles.items(), key=lambda kv: -kv[1]["chars"])[:rows]:
        out.append(f"{fam} | {size} | {s['lines']} | {100 * s['chars'] / total:.1f}% | "
                   f"{statistics.median(s['widths']):.0f} | {len(s['pages'])} | " + " / ".join(s["samples"]))
    return "\n".join(out)


def rows_of(page):
    """Runs on one baseline, close together, read as one line."""
    out = []
    for r in sorted(page.runs, key=lambda r: (round((r.y + r.h / 2) / 4), r.x)):
        last = out[-1][-1] if out else None
        if last and abs((r.y + r.h / 2) - (last.y + last.h / 2)) < 5 and -4 <= r.x - last.x2 < 1.2 * last.size:
            out[-1].append(r)
        else:
            out.append([r])
    return [(min(r.x for r in row), min(r.y for r in row), max(r.x2 for r in row), max(r.y2 for r in row),
             max(row, key=lambda r: len(r.text)), " ".join(" ".join(r.text.split()) for r in row)) for row in out]


def by_face(found, rows=12, samples=5):
    """[(run, text)] grouped by typeface"""
    groups = collections.defaultdict(list)
    for r, text in found:
        groups[r.fam, r.size, r.bold].append(text[:90])
    return "\n".join(f"{fam} | {size}{' bold' if bold else ''} | {len(t)} lines | " + " / ".join(t[:samples])
                     for (fam, size, bold), t in sorted(groups.items(), key=lambda kv: -len(kv[1]))[:rows])


def evidence(loaded):
    styles = census(loaded)
    main = max(styles, key=lambda k: styles[k]["chars"]) if styles else ("", 0)
    tops, pointers, bylines, unders, above_text = [], [], [], [], []
    for page in loaded:
        rows = rows_of(page)
        tops.append(f"page {page.num}: " + " | ".join(t for x, y, x2, y2, r, t in rows if y < page.height * 0.06)[:160])
        for x, y, x2, y2, r, text in rows:
            if POINTER.search(text) and len(text) < 90:
                pointers.append((r, text))
            if re.match(r"(?i)by\s+[a-z]", text) and len(text) < 60:
                bylines.append((r, text))
        story = [r for r in page.runs if (r.fam, r.size) == main and r.w > 100]
        for x, y, x2, y2, r, text in rows:
            if (r.fam, r.size) != main and len(text) < 60 and r.size <= main[1] + 3 and len(text) > 5:
                below = [b for b in story if 0 <= b.y - y2 < 45 and abs(b.x - x) < 40]
                over = [b for b in story if 0 <= y - b.y2 < 12 and abs(b.x - x) < 40]
                if below and not over:
                    above_text.append((r, text))
        for box in page.images:
            if box[2] - box[0] > 120 and box[3] - box[1] > 100:
                unders += [(r, text) for x, y, x2, y2, r, text in rows
                           if -4 <= y - box[3] <= 30 and x >= box[0] - 15 and x2 <= box[2] + 15]
    return "\n".join(["TYPEFACES", table(styles), "", "TOP OF EACH PAGE (running heads)", *tops, "",
                      "LINES THAT MAY BE CONTINUATION NOTES, by typeface", by_face(pointers, 10, 8), "",
                      "LINES STARTING WITH 'By', by typeface", by_face(bylines), "",
                      "SHORT LINES THAT OPEN A COLUMN OF STORY TEXT (bylines, datelines, subheads), by typeface",
                      by_face(above_text), "", "LINES DIRECTLY UNDER PICTURES (captions, credits), by typeface",
                      by_face(unders)])


if __name__ == "__main__":
    print(table(census(load(sys.argv[1], int(sys.argv[2]) if len(sys.argv) > 2 else 12)), 40))
