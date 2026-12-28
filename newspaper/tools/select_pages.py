#!/usr/bin/env python3
"""Choose which pages to label, split into tuning and held-out, and render them.
usage: select_pages.py $NEWS_DATA [--unseen PAPER] [--skip NAME,NAME]   writes pages.json and renders/
--skip leaves out pages by name (paper-date-pN), such as pages already keyed somewhere else."""
import collections, json, pathlib, random, re, subprocess, sys

root = pathlib.Path(sys.argv[1])
unseen = sys.argv[sys.argv.index("--unseen") + 1] if "--unseen" in sys.argv else None
skip = set(sys.argv[sys.argv.index("--skip") + 1].split(",")) if "--skip" in sys.argv else set()
rng = random.Random(7)
issues = collections.defaultdict(list)
for m in json.loads((root / "manifest.json").read_text()):
    issues[m["paper"]].append(m)


def pages_of(pdf):
    """(front page, other text-heavy pages, those of them with continuation wording)"""
    texts = subprocess.run(["pdftotext", "-q", pdf, "-"], capture_output=True, text=True, errors="replace").stdout.split("\f")
    dense = []
    for n, t in enumerate(texts, 1):
        t = t.strip()
        # prose, not an advertisement (little text) or a table page (mostly figures)
        if len(t) > 3500 and sum(c.isdigit() for c in t) < 0.12 * len(t):
            dense.append(n)
    dense = dense or [n for n, t in enumerate(texts, 1) if len(t.strip()) > 500] or [1]
    front, rest = dense[0], dense[1:] or dense
    jumps = [n for n in rest if re.search(r"(?i)continued (on|from)|turn to|see [A-Z ]*page|→", texts[n - 1])]
    return front, rest, jumps or rest


chosen = []
(root / "renders").mkdir(exist_ok=True)
for paper, items in sorted(issues.items()):
    items.sort(key=lambda m: m["date"], reverse=True)
    if len(items) >= 4:
        plan = [(0, "front", "tune"), (0, "jump", "tune"), (1, "dense", "tune"), (2, "front", "holdout"), (3, "jump", "holdout")]
    else:  # few issues: tune and hold back pages of both the newest and the oldest, in case they are made differently
        plan = [(0, "front", "tune"), (-1, "jump", "tune"), (0, "dense", "tune"), (-1, "front", "holdout"), (0, "jump", "holdout")]
    taken = set()
    for index, kind, split in plan:
        m = items[index]
        front, rest, jumps = pages_of(m["pdf"])
        pool = [front] if kind == "front" else [n for n in (jumps if kind == "jump" else rest) if (m["date"], n) not in taken]
        pool = [n for n in pool if f"{paper}-{m['date']}-p{n}" not in skip]
        pool = pool or [n for n in rest if (m["date"], n) not in taken and f"{paper}-{m['date']}-p{n}" not in skip]
        if not pool:  # the page asked for is taken or skipped and there is no other
            continue
        page = rng.choice(pool)
        if (m["date"], page) in taken:
            continue
        taken.add((m["date"], page))
        name = f"{paper}-{m['date']}-p{page}"
        subprocess.run(["pdftoppm", "-q", "-r", "100", "-f", str(page), "-l", str(page), "-png", "-singlefile", m["pdf"],
                        str(root / "renders" / name)], check=True)
        chosen.append(dict(name=name, paper=paper, date=m["date"], page=page, pdf=m["pdf"],
                           split="holdout" if paper == unseen else split, render=str(root / "renders" / (name + ".png"))))
(root / "pages.json").write_text(json.dumps(chosen, indent=1))
count = collections.Counter((c["paper"], c["split"]) for c in chosen)
print(f"{len(chosen)} pages:", ", ".join(f"{p} {s} {n}" for (p, s), n in sorted(count.items())))
