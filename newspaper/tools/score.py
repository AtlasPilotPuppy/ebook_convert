#!/usr/bin/env python3
"""Score the parser against hand-read answer keys (TRUTH_FORMAT.md).

usage: score.py --split tune|holdout [--model none|lm|pair] [--json] [-v] [--data DIR] [--parser-cmd CMD]
Data: $NEWS_DATA (or --data) holding pages.json and truth/<split>/<page name>.json. Only the labelled pages
are parsed. Pages without a key are skipped and counted. For the holdout split only totals are printed.

Characters are letters and digits of the words `pdftotext -bbox` finds (not the parser's own extraction).
A parsed article "has" a printed line when its paragraphs contain it (spaces, hyphens and punctuation
ignored). Parsed articles are paired one-to-one with true stories, largest shared text first (stories with no
running text by headline). Watermark pieces inside a column and a closing page pointer are not story text.
A headline also counts when the article carries it as a headline block on the page (joined continuations).

The composite score, 0-100, is the plain mean of these percentages (those with nothing to count are left out):
  completeness    story characters inside the key's columns that reach some article
  grouping        story characters that are in their story's own article
  stories_right   stories with >= 98% of their characters and <= 3% foreign text
  reading_order   consecutive printed lines of a story that are consecutive in its article
  headlines       stories whose article carries the headline
  bylines         printed bylines that are in the article's byline
  captions        printed captions attached to the right photograph
  photos_found    photographs found (overlap IoU >= 0.5)
  photos_story    photographs that belong to a story and are in its article
  ad_precision    reported advertisements that lie mostly on true ones and hold no story text
  ad_recall       true advertisements at least half covered by reported ones that hold no story text
  jumps           "continued" pointers found with the right page label
Seconds per page and model calls are reported beside it. --links also parses each of the split's issues whole
and reports the share of page pointers that are joined or linked (not in the composite; for holdout a total).
--parser-cmd scores another parser: a command that takes the same profile and pages and writes the same JSON
(PARITY.md). A non-zero exit counts as an empty parse. The key's words still come from pdftotext here."""
import argparse
import collections
import difflib
import json
import os
import pathlib
import statistics
import sys
import tempfile
import time
import traceback
import types
import unicodedata

sys.path[:0] = [str(pathlib.Path(__file__).resolve().parent.parent), str(pathlib.Path(__file__).resolve().parent)]

import parsercmd  # noqa: E402
from newsparse import extract, jumps, model, parse, profile  # noqa: E402

PX = 0.72  # key pixels (100 dpi) -> points
METRICS = ["completeness", "grouping", "stories_right", "reading_order", "headlines", "bylines", "captions",
           "photos_found", "photos_story", "ad_precision", "ad_recall", "jumps"]


def norm(text):
    return "".join(c for c in unicodedata.normalize("NFKC", text or "").lower() if c.isalnum())


def inside(word, box, slack=1.5):
    cx, cy = (word[0] + word[2]) / 2, (word[1] + word[3]) / 2
    return box[0] - slack <= cx <= box[2] + slack and box[1] - slack <= cy <= box[3] + slack


def points(box):
    return [v * PX for v in box] if box else None


def iou(a, b):
    w, h = min(a[2], b[2]) - max(a[0], b[0]), min(a[3], b[3]) - max(a[1], b[1])
    if w <= 0 or h <= 0:
        return 0.0
    i = w * h
    return i / ((a[2] - a[0]) * (a[3] - a[1]) + (b[2] - b[0]) * (b[3] - b[1]) - i)


def covered(box, others, steps=24):
    """Share of box lying on any of the other boxes (sampled)."""
    hit = 0
    for i in range(steps):
        x = box[0] + (box[2] - box[0]) * (i + 0.5) / steps
        for j in range(steps):
            y = box[1] + (box[3] - box[1]) * (j + 0.5) / steps
            hit += any(o[0] <= x <= o[2] and o[1] <= y <= o[3] for o in others)
    return hit / steps ** 2


def lines_of(words):
    """Words of one column -> printed lines, top to bottom."""
    lines = []
    for w in sorted(words, key=lambda w: ((w[1] + w[3]) / 2, w[0])):
        mid = (w[1] + w[3]) / 2
        if lines and mid - lines[-1][0] < 0.45 * (w[3] - w[1]):
            lines[-1][1].append(w)
        else:
            lines.append((mid, [w]))
    return [sorted(ws, key=lambda w: w[0]) for _, ws in lines]


def overlay_fragments(words, stories):
    """Indices of one- or two-letter words far taller than the text of the column they lie in: pieces of a
    watermark printed across it (or a drop cap). They are not lines of the story."""
    out = set()
    for s in stories:
        for column in s.get("columns") or []:
            box = points(column)
            mine = [i for i, w in enumerate(words) if inside(w, box)]
            if mine:
                usual = statistics.median(words[i][3] - words[i][1] for i in mine)
                out.update(i for i in mine if len(words[i][4]) <= 2 and words[i][3] - words[i][1] > 1.6 * usual)
    return out


def without_pointer(lines, label):
    """Story lines with a closing page pointer ("B9", "Page 6") taken off the last one."""
    if not lines or not label:
        return lines
    last = list(lines[-1])
    word = last[-1][1][4].strip("()[].,")
    if any(c.isdigit() for c in word) and jumps.label(word) == jumps.label(str(label)):
        last.pop()
        if last and last[-1][1][4].lower() in ("page", "p."):
            last.pop()
    return lines[:-1] + ([last] if last else [])


def score_page(key, output, number, words, tally):
    """Add one page's counts to tally ({metric: [right, out of]}); -> notes on what was missed."""
    notes = []

    def count(metric, right, total):
        tally[metric][0] += right
        tally[metric][1] += total

    page = next((p for p in output["pages"] if p["page"] == number), dict(blocks=[]))
    arts = {a["id"]: a for a in output["articles"]}
    on_page = {b["article"] for b in page["blocks"] if b.get("article") in arts}
    text = {i: norm("".join(arts[i]["paragraphs"])) for i in on_page}
    bodies = [(b["box"], b["article"]) for b in page["blocks"] if b["type"] == "body" and b.get("article") in on_page]
    stories = key.get("stories") or []
    skip = overlay_fragments(words, stories)
    words = [w for i, w in enumerate(words) if i not in skip]

    # the true stories' words, line by line in reading order; a word belongs to one story
    used, truth = set(), []
    for s in stories:
        lines = []
        for column in s.get("columns") or []:
            box = points(column)
            mine = [i for i, w in enumerate(words) if i not in used and inside(w, box)
                    and not w[4].startswith(("\u2192", "\u00bb"))]  # an arrow to another page is not story text
            used.update(mine)
            lines += [[(i, words[i]) for i in mine if words[i] in line] for line in lines_of([words[i] for i in mine])]
        truth.append(without_pointer([l for l in lines if l], s.get("continues_to")))

    # which articles hold each word
    holds = collections.defaultdict(set)  # word index -> article ids
    for lines in truth:
        for line in lines:
            whole = norm("".join(w[4] for _, w in line))
            owners = {a for a, t in text.items() if len(whole) >= 8 and whole in t}
            boxed = {a for box, a in bodies if any(inside(w, box) for _, w in line)}
            owners = owners & boxed or owners
            for i, w in line:
                holds[i] |= owners or {a for box, a in bodies if inside(w, box) and norm(w[4]) in text[a]}

    size = {i: len(norm(words[i][4])) for i in range(len(words))}
    totals = [sum(size[i] for l in lines for i, _ in l) for lines in truth]
    share = collections.defaultdict(int)
    for n, lines in enumerate(truth):
        for l in lines:
            for i, _ in l:
                for a in holds[i]:
                    share[n, a] += size[i]
    assigned, taken = {}, set()
    for (n, a), v in sorted(share.items(), key=lambda kv: (-kv[1], kv[0])):
        if n not in assigned and a not in taken and v:
            assigned[n] = a
            taken.add(a)

    def matches(value, head):
        value = norm(value)
        return value.startswith(head) or difflib.SequenceMatcher(None, head, value[:len(head)]).ratio() >= 0.85

    def headed(a, head):
        """The article's headline, or one printed on this page: a joined continuation keeps the first one."""
        own = [b.get("text", "") for b in page["blocks"] if b["type"] == "headline" and b.get("article") == a]
        return any(matches(v, head) for v in [arts[a]["headline"]] + own if v)

    for n, s in enumerate(stories):  # a story with no running text is the article under its headline
        head = norm(s.get("headline"))
        if head and not totals[n]:
            a = next((a for a in sorted(on_page) if a not in taken and headed(a, head)), None)
            if a:
                assigned[n] = a
                taken.add(a)

    for n, (s, lines) in enumerate(zip(stories, truth)):
        sid, total = s.get("id", n), totals[n]
        a = assigned.get(n)
        if total:
            reach = sum(size[i] for l in lines for i, _ in l if holds[i])
            have = share.get((n, a), 0)
            mine = {i for l in lines for i, _ in l}
            foreign = 0
            if a:
                boxes = [box for box, owner in bodies if owner == a]
                foreign = sum(size[i] for i, w in enumerate(words) if i not in mine
                              and (a in holds.get(i, ()) or any(inside(w, b, 0) for b in boxes) and norm(w[4]) in text[a]))
            count("completeness", reach, total)
            count("grouping", have, total)
            right = have >= 0.98 * total and foreign <= max(0.03 * total, 20)
            count("stories_right", int(right), 1)
            plain = [x for x in (norm("".join(w[4] for _, w in l)) for l in lines) if x]
            kept = sum(a is not None and x + y in text[a] for x, y in zip(plain, plain[1:]))
            count("reading_order", kept, max(0, len(plain) - 1))
            if not right:
                notes.append(f"story {sid}: {100 * reach / total:.0f}% reaches the book, {100 * have / total:.0f}% in one "
                             f"article, {foreign} foreign chars, order {kept}/{max(0, len(plain) - 1)}")
        article = arts.get(a)
        head = norm(s.get("headline"))
        if head:
            pool = ([a] if a else []) if total else on_page
            ok = any(headed(i, head) for i in pool)
            count("headlines", int(ok), 1)
            if not ok:
                notes.append(f"story {sid}: headline {s.get('headline')!r} got {article['headline'][:60] if article else None!r}")
        if s.get("byline_box"):
            box = points(s["byline_box"])
            want = [norm(w[4]) for w in words if inside(w, box) and "@" not in w[4]]
            want = [w for w in want if w]
            if want:
                got = norm(article["byline"]) if article else ""
                ok = sum(len(w) for w in want if w in got) >= 0.6 * sum(map(len, want))
                count("bylines", int(ok), 1)
                if not ok:
                    notes.append(f"story {sid}: byline {' '.join(want)!r} got {article['byline'] if article else None!r}")
        for field in ("continues_to", "continued_from"):
            if s.get(field):
                pool = [article] if total else [arts[i] for i in on_page]
                ok = any(x and x[field] and jumps.label(x[field]) == jumps.label(str(s[field])) for x in pool)
                count("jumps", int(ok), 1)
                if not ok:
                    notes.append(f"story {sid}: {field} {s[field]!r} got {article[field] if article else None!r}")

    # photographs and captions
    true_photos = key.get("photos") or []
    found = [b for b in page["blocks"] if b["type"] == "photo"]
    pairs = sorted(((iou(points(t["box"]), f["box"]), i, j) for i, t in enumerate(true_photos) for j, f in enumerate(found)),
                   reverse=True)
    match, seen = {}, set()
    for v, i, j in pairs:
        if v >= 0.5 and i not in match and j not in seen:
            match[i] = j
            seen.add(j)
    count("photos_found", len(match), len(true_photos))
    count("photo_precision", len(match), len(found))
    number_of = {s.get("id"): n for n, s in enumerate(stories)}
    images = [(im, a) for a, art in arts.items() if a in on_page for im in art["images"]]
    for i, t in enumerate(true_photos):
        f = found[match[i]] if i in match else None
        image = next((im for im, _ in images if f and iou(im["box"], f["box"]) > 0.9), None)
        if i not in match:
            notes.append(f"photo {t.get('story')} at {t['box']}: not found")
        n = number_of.get(t.get("story"))
        if n is not None:
            ok = bool(f) and f.get("article") is not None and f.get("article") == assigned.get(n)
            count("photos_story", int(ok), 1)
            if f and not ok:
                notes.append(f"photo of story {t.get('story')}: in {f.get('article')}, story is {assigned.get(n)}")
        if t.get("caption_box"):
            box = points(t["caption_box"])
            want = [w for w in (norm(w[4]) for w in words if inside(w, box)) if w]
            if not want:
                continue
            if image:
                got = norm(image["caption"] + " " + image["credit"])
            elif f and not f.get("article"):  # a picture in no story keeps its caption as a block
                got = norm(" ".join(b["text"] for b in page["blocks"] if b["type"] == "caption" and not b.get("article")
                                    and iou_near(b["box"], f["box"])))
            else:
                got = ""
            ok = sum(len(w) for w in want if w in got) >= 0.7 * sum(map(len, want))
            count("captions", int(ok), 1)
            if not ok:
                notes.append(f"caption of photo {t.get('story')} at {t['box']}: got {got[:50]!r}")
    for f in (b for j, b in enumerate(found) if j not in seen):
        notes.append(f"extra photo at {[round(v / PX) for v in f['box']]}")

    true_ads = [points(a) for a in key.get("ads") or []]
    ads = [b["box"] for b in page["blocks"] if b["type"] == "ad"]
    story_words = [words[i] for lines in truth for line in lines for i, _ in line]

    def swallows(ad):  # a box holding story text is no advertisement, whatever else it covers
        return sum(len(norm(w[4])) for w in story_words if inside(w, ad, 0)
                   and not any(inside(w, t) for t in true_ads)) > 200

    real = [a for a in ads if not swallows(a)]
    hit = [covered(t, real) >= 0.5 for t in true_ads]
    good = [a in real and covered(a, true_ads) >= 0.5 for a in ads]
    count("ad_recall", sum(hit), len(hit))
    count("ad_precision", sum(good), len(good))
    notes += [f"advertisement missed at {[round(v / PX) for v in t]}" for t, ok in zip(true_ads, hit) if not ok]
    notes += [f"false advertisement at {[round(v / PX) for v in a]}" for a, ok in zip(ads, good) if not ok]
    return notes


def iou_near(a, b, reach=60):
    return min(a[2], b[2]) - max(a[0], b[0]) > -reach and min(a[3], b[3]) - max(a[1], b[1]) > -reach


def summarise(tally):
    out = {}
    for m in METRICS:
        right, total = tally[m]
        out[m] = round(100 * right / total, 1) if total else None
    if not tally["ad_precision"][1] and tally["ad_recall"][1]:
        out["ad_precision"] = 0.0  # there were advertisements and none was reported
    values = [v for v in out.values() if v is not None]
    out["composite"] = round(sum(values) / len(values), 1) if values else None
    right, total = tally["photo_precision"]
    out["photo_precision"] = round(100 * right / total, 1) if total else None
    out["counts"] = {m: tally[m] for m in METRICS}
    return out


def add(total, part):
    for m, (right, out_of) in part.items():
        total[m][0] += right
        total[m][1] += out_of


def new_tally():
    return collections.defaultdict(lambda: [0, 0])


def words_of(pdf, page):
    with tempfile.TemporaryDirectory() as d:
        found = extract.words(pdf, page, page, d).get(page, [])
    return [(x1 / extract.K, y1 / extract.K, x2 / extract.K, y2 / extract.K, t) for x1, y1, x2, y2, t in found]


class Direct:
    """The parser of this repository, called in this process."""

    def __init__(self, tier):
        self.scorer = model.Scorer(tier)

    def output(self, pdf, paper, numbers=None):
        """The issue's parse as TRUTH_FORMAT.md writes it."""
        return parse.to_json(parse.parse(pdf, profile.load(paper), numbers, scorer=self.scorer))

    def followed(self, pdf, paper):
        """(page pointers followed, page pointers) over a whole issue."""
        return jumps.followed(parse.parse(pdf, profile.load(paper), scorer=self.scorer).articles)

    @property
    def tier(self):
        return self.scorer.tier

    @property
    def calls(self):
        return self.scorer.calls

    def report(self, error):
        traceback.print_exc()

    def close(self):
        self.scorer.close()


class Command:
    """Another parser, run as a command for each issue."""

    def __init__(self, cmd, tier):
        self.cmd, self.tier, self.calls = cmd, tier, 0

    def output(self, pdf, paper, numbers=None):
        data = parsercmd.parse(self.cmd, pdf, profile.find(paper).resolve(), numbers, self.tier)
        stats = data.get("stats") or {}
        self.calls += stats.get("model_calls", 0)
        self.tier = stats.get("model", self.tier)
        return data

    def followed(self, pdf, paper):
        calls = self.calls
        data = self.output(pdf, paper)
        self.calls = calls  # like the direct run, link parsing does not count
        return jumps.followed([types.SimpleNamespace(
            joined=a["joined"], tail_continues=a["tail_continues"], continues_to=a["continues_to"],
            continued_from=a["continued_from"], link=a["linked_article"]) for a in data["articles"]])

    def report(self, error):
        print(f"{error}\n{getattr(error, 'stderr', '')[-4000:]}", file=sys.stderr)

    def close(self):
        pass


def parser_for(tier, parser_cmd):
    return Command(parser_cmd, tier) if parser_cmd else Direct(tier)


def issue_links(data, split, tier="none", parser_cmd=None):
    """(pointers followed, pointers) over the whole issues that have pages in the split."""
    listed = json.loads((pathlib.Path(data) / "pages.json").read_text())
    parser, good, total = parser_for(tier, parser_cmd), 0, 0
    try:
        for paper, pdf in sorted({(p["paper"], p["pdf"]) for p in listed if p["split"] == split}):
            try:
                g, t = parser.followed(pdf, paper)
            except Exception:  # details could quote a held-out page
                continue
            good, total = good + g, total + t
    finally:
        parser.close()
    return good, total


def run(data, split, tier="none", verbose=False, parser_cmd=None):
    data = pathlib.Path(data)
    listed = json.loads((data / "pages.json").read_text())
    secret = split == "holdout"
    seen_papers = {p["paper"] for p in listed if p["split"] == "tune"}
    groups, missing, unprofiled = collections.defaultdict(list), 0, 0
    for p in listed:
        if p["split"] != split:
            continue
        path = data / "truth" / split / f"{p['name']}.json"
        try:
            key = json.loads(path.read_text())
        except FileNotFoundError:
            missing += 1
            continue
        except ValueError:
            missing += 1
            print(f"unreadable key{'' if secret else ': ' + str(path)}", file=sys.stderr)
            continue
        groups[p["paper"], p["pdf"]].append((p, key))

    total, seen, unseen = new_tally(), new_tally(), new_tally()
    papers, pages_done, failed, seconds = collections.defaultdict(new_tally), 0, 0, 0.0
    parser = parser_for(tier, parser_cmd)
    try:
        for (paper, pdf), items in sorted(groups.items()):
            try:
                profile.load(paper)
                if os.environ.get("NEWS_PROFILES"):  # a missing draft falls back to the repository's: say which is used
                    print(f"profile for {paper}: {profile.find(paper)}", file=sys.stderr)
            except FileNotFoundError:
                unprofiled += len(items)
                continue
            numbers = [p["page"] for p, _ in items]
            started = time.monotonic()
            try:
                output = parser.output(pdf, paper, numbers)
            except Exception as e:  # scored as an empty parse; details could quote the page
                failed += len(items)
                output = dict(pages=[], articles=[])
                if not secret:
                    parser.report(e)
            seconds += time.monotonic() - started
            for p, key in items:
                tally = new_tally()
                try:
                    notes = score_page(key, output, p["page"], words_of(pdf, p["page"]), tally)
                except Exception:
                    failed += 1
                    if not secret:
                        traceback.print_exc()
                    continue
                pages_done += 1
                add(total, tally)
                add(seen if paper in seen_papers else unseen, tally)
                add(papers[paper], tally)
                if verbose and not secret:
                    s = summarise(tally)
                    print(f"{p['name']}: composite {s['composite']}", file=sys.stderr)
                    for n in notes:
                        print(f"    {n}", file=sys.stderr)
    finally:
        parser.close()

    result = dict(split=split, model=parser.tier, pages=pages_done, missing_keys=missing, no_profile=unprofiled,
                  failed=failed, seconds_per_page=round(seconds / pages_done, 2) if pages_done else None,
                  model_calls=parser.calls, **summarise(total))
    if secret:  # totals only; the paper never tuned on is totalled apart
        result["seen_papers_composite"] = summarise(seen)["composite"]
        result["unseen_paper"] = {k: v for k, v in summarise(unseen).items() if k != "counts"}
    else:
        result["papers"] = {name: summarise(t)["composite"] for name, t in sorted(papers.items())}
    return result


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--split", choices=["tune", "holdout"], required=True)
    ap.add_argument("--model", choices=["none", "lm", "pair"], default="none")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--links", action="store_true", help="also parse whole issues and report pointers followed")
    ap.add_argument("-v", "--verbose", action="store_true", help="what was missed on each page (tune only)")
    ap.add_argument("--data", default=os.environ.get("NEWS_DATA"), help="default $NEWS_DATA")
    ap.add_argument("--parser-cmd", metavar="CMD", help="score this command instead of the parser here (PARITY.md)")
    args = ap.parse_args()
    if not args.data:
        ap.error("set NEWS_DATA or give --data")
    r = run(args.data, args.split, args.model, args.verbose, args.parser_cmd)
    if args.links:
        r["links"] = issue_links(args.data, args.split, args.model, args.parser_cmd)
    if args.json:
        print(json.dumps(r, indent=1))
        return
    print(f"{r['split']} model={r['model']}: {r['pages']} pages scored, {r['missing_keys']} without a key, "
          f"{r['no_profile']} without a profile, {r['failed']} failed; {r['seconds_per_page']} s/page, "
          f"{r['model_calls']} model calls")
    for m in METRICS:
        right, total = r["counts"][m]
        value = "-" if r[m] is None else f"{r[m]:5.1f}"
        print(f"  {m:14s} {value}   ({right}/{total})")
    print(f"  {'composite':14s} {r['composite'] if r['composite'] is not None else '-'}")
    print(f"  (photo precision, not in the composite: {r['photo_precision']})")
    if args.links:
        good, total = r["links"]
        print(f"  (page pointers joined or linked over whole issues: {good}/{total})")
    if "papers" in r:
        print("  by paper: " + ", ".join(f"{k} {v}" for k, v in r["papers"].items()))
    else:
        print(f"  seen papers composite {r['seen_papers_composite']}; unseen paper composite {r['unseen_paper']['composite']}")


if __name__ == "__main__":
    main()
