#!/usr/bin/env python3
"""Health of a parse of a full issue, with no answer key: the signals to watch on periodic samples.
usage: check.py PDF --profile NAME [--pages 1,3] [--model none|lm|pair] [-l] [--save FILE] [--baseline FILE]
       [--against OTHER_PROFILE]   (both -l and --against quote the paper: keep their output out of the repository)
--save adds the figures (numbers only) to a JSON baseline; give it several normal issues (a weekday, a weekend).
--baseline compares with it and exits 1 only if something is worse than on every saved issue.
-l lists every article (it quotes the paper: do not save it in the repository)."""
import argparse
import collections
import hashlib
import json
import os
import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from newsparse import extract, jumps, parse, profile
from newsparse.__main__ import pages_arg


# a word broken after a ligature: "offi cial", "fi rm"
SPLIT = re.compile(r"(?<![-\w])(?:[Ff][il]|[A-Za-z]*ff[il]) (?=[a-z]{2})")


def health(issue, prof, loaded):
    arts = issue.articles
    n = max(1, len(arts))
    in_ads = {num: [b.box for b in r.blocks if b.type == "ad"] for num, r in issue.pages.items()}
    body = sum(len(r.text.strip()) for page in loaded for r in page.runs
               if parse.body_match(r, prof) and r.y > page.height * 0.045
               and not any(a[0] <= r.x + r.w / 2 <= a[2] and a[1] <= r.y + r.h / 2 <= a[3] for a in in_ads.get(page.num, [])))
    kept = sum(len(a.text) for a in arts)
    pointers = [a for a in arts if a.continues_to]
    kinds = collections.Counter(b.type for b in issue.blocks)
    loose = sum(len(b.text) for b in issue.blocks if b.article is None and b.type in ("other", "caption", "headline"))
    placed = sum(len(b.text) for b in issue.blocks if b.type == "body")
    in_no_story = sum(b.type == "photo" and b.article is None for b in issue.blocks)
    good, total = jumps.followed(arts)
    return dict(
        pointers_followed=round(100 * good / total) if total else None, page_pointers=total,
        labels_read=sum(bool(r.printed) for r in issue.pages.values()),
        pages=len(issue.pages), articles=len(arts), sections=len({a.section for a in arts}),
        unassigned_text=round(100 * loose / max(1, loose + placed)), photos_in_no_story=in_no_story,
        body_reaching=round(100 * min(1, kept / max(1, body))),
        no_headline=round(100 * sum(not a.headline for a in arts) / n),
        cut_off=round(100 * sum(bool(a.paragraphs) and not parse.STOP.search(a.paragraphs[-1][0]) and not a.continues_to for a in arts) / n),
        starts_mid=round(100 * sum(bool(a.paragraphs) and a.paragraphs[0][0][:1].islower() and not a.continued_from for a in arts) / n),
        split_words=sum(len(SPLIT.findall(a.headline + " " + a.text)) for a in arts),
        pointers=len(pointers), joined=sum(a.joined for a in pointers), linked=sum(a.link is not None for a in pointers),
        photos=kinds["photo"], captioned=sum(bool(i["caption"]) for a in arts for i in a.images), ads=kinds["ad"],
        pages_without_articles=sum(not r.articles for r in issue.pages.values()),
        seconds_per_page=round(issue.seconds / max(1, len(issue.pages)), 2), model_calls=issue.model_calls)


# what moves when a redesign or a wrong rule breaks a profile: figure -> (the bad direction, how far it may go)
WATCH = dict(body_reaching=(-1, 5), no_headline=(1, 10), cut_off=(1, 12), starts_mid=(1, 8), unassigned_text=(1, 12),
             pointers_followed=(-1, 25), label_share=(-1, 30), caption_share=(-1, 25))


def shares(h):
    """Figures that do not depend on how thick the issue is."""
    return dict(h, label_share=round(100 * h["labels_read"] / max(1, h["pages"])),
                caption_share=round(100 * h["captioned"] / h["photos"]) if h.get("photos") else None,
                per_page=h["articles"] / max(1, h["pages"]))


def baselines(saved):
    """A saved baseline is one issue's figures or a list of them: the spread of a paper's normal issues."""
    return saved if isinstance(saved, list) else [saved]


def worse_than(now, then):
    """-> {figure: (old, new)} for what is worse than one saved issue by more than the usual difference"""
    now, then = shares(now), shares(then)
    out = {key: (then[key], now[key]) for key, (bad, room) in WATCH.items()
           if now.get(key) is not None and then.get(key) is not None and (now[key] - then[key]) * bad > room}
    if then["per_page"] and not 0.5 <= now["per_page"] / then["per_page"] <= 2:
        out["articles per page"] = (round(then["per_page"], 1), round(now["per_page"], 1))
    if now["sections"] < 0.5 * then["sections"]:
        out["sections"] = (then["sections"], now["sections"])
    return out


def drifted(now, saved):
    """-> what is worse than every saved issue; the figure shown is the nearest one"""
    found = [worse_than(now, then) for then in baselines(saved)]
    everywhere = [key for key in found[0] if all(key in f for f in found[1:])]
    return [f"{key} {min((f[key] for f in found), key=lambda v: abs(v[1] - v[0]))[0]} -> {found[0][key][1]}"
            for key in everywhere]


def issue_id(pdf):
    """Names an issue in a baseline without recording where it was."""
    with open(pdf, "rb") as f:
        return hashlib.sha1(f.read(1 << 22)).hexdigest()[:12] + f"-{os.path.getsize(pdf)}"


def flat_pages(loaded):
    """Pages that are one picture with text laid over it: nothing on them can be cut out as a photo."""
    return sum(any((x2 - x1) * (y2 - y1) >= 0.9 * page.width * page.height for x1, y1, x2, y2 in page.images)
               for page in loaded)


def differences(before, after):
    """What another profile would change over a whole issue: the score sees few of these."""
    def kinds(issue):
        return collections.Counter((b.page, b.type) for b in issue.blocks)

    def filed(issue):
        return {(a.page, a.headline): a.section for a in issue.articles if a.headline}

    was, now = kinds(before), kinds(after)
    out = [f"stories {len(before.articles)} -> {len(after.articles)}"]
    types = sorted({kind for _, kind in was | now})
    changed = [(k, sum(v for (_, t), v in was.items() if t == k), sum(v for (_, t), v in now.items() if t == k))
               for k in types]
    out += [f"{k} blocks {a} -> {b}" for k, a, b in changed if a != b]
    pages = sorted({page for page, kind in was | now if was[page, kind] != now[page, kind]})
    if pages:
        out.append("pages that differ: " + ", ".join(map(str, pages[:30])) + (" ..." if len(pages) > 30 else ""))
    old, new = filed(before), filed(after)
    moved = [(key, old[key], new[key]) for key in old.keys() & new.keys() if old[key] != new[key]]
    out.append(f"stories moved to another section: {len(moved)}")
    out += [f"  p{page} {head[:50]!r}: {a or '-'} -> {b or '-'}" for (page, head), a, b in sorted(moved)[:8]]
    lost, gained = sorted(old.keys() - new.keys()), sorted(new.keys() - old.keys())
    out += [f"headlines gone {len(lost)}, new {len(gained)}"]
    out += [f"  gone p{page} {head[:60]!r}" for page, head in lost[:8]] + [f"  new  p{page} {head[:60]!r}" for page, head in gained[:8]]

    def captions(issue):
        return collections.Counter(i["caption"] for a in issue.articles for i in a.images if i["caption"])

    out.append(f"captions no longer the same: {sum((captions(before) - captions(after)).values())} "
               f"of {sum(captions(before).values())}")
    return out


def stray_faces(issue, loaded):
    """Faces of long stretches of type that reached no story: a paper's second story face shows up here."""
    runs = {page.num: page.runs for page in loaded}
    out = collections.Counter()
    for b in issue.blocks:
        if b.article is None and b.type in ("other", "caption", "byline") and len(b.text) > 350:
            faces = collections.Counter()
            for r in runs.get(b.page, []):
                if b.box[0] <= r.x + r.w / 2 <= b.box[2] and b.box[1] <= r.y + r.h / 2 <= b.box[3]:
                    faces[r.fam] += len(r.text)
            if faces:
                out[faces.most_common(1)[0][0]] += len(b.text)
    return out


def eaten_headlines(prof, loaded):
    """Families a profile throws out although they set type as large as headlines: a story may lose its title."""
    # the same words page after page are a watermark, not a headline
    often = collections.Counter(text for page in loaded for text in {r.text for r in page.runs})
    big = collections.Counter(r.fam for page in loaded for r in page.runs
                              if r.size >= 1.5 * prof["head_min"] and r.y > 0.1 * page.height and often[r.text] < 3
                              and re.search(prof["pullquote"] + "|" + prof["drop"], r.fam))
    return sorted(fam for fam, n in big.items() if n >= 3)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("pdf")
    ap.add_argument("--profile", required=True)
    ap.add_argument("--pages", type=pages_arg)
    ap.add_argument("--model", choices=["none", "lm", "pair"], default="none")
    ap.add_argument("-l", "--list", action="store_true")
    ap.add_argument("--against", metavar="PROFILE", help="another profile: list what differs from it over the issue")
    ap.add_argument("--save", type=pathlib.Path, help="add this issue's figures to the paper's baseline file")
    ap.add_argument("--baseline", type=pathlib.Path, help="compare with figures saved earlier; exit 1 on a drift")
    args = ap.parse_args()
    prof = profile.load(args.profile)
    print(f"profile: {profile.find(args.profile)}", file=sys.stderr)
    issue = parse.parse(args.pdf, prof, args.pages, args.model)
    loaded = extract.Document(args.pdf, args.pages).load()
    h = dict(health(issue, prof, loaded), issue=issue_id(args.pdf), flat_pages=flat_pages(loaded))
    print(f"{prof['name']}: {h['pages']} pages, {h['articles']} articles | body text reaching an article {h['body_reaching']}% | "
          f"no headline {h['no_headline']}% | cut off mid-sentence {h['cut_off']}% | starts mid-sentence {h['starts_mid']}%\n"
          f"  pointers {h['pointers']} ({h['joined']} joined, {h['linked']} linked) | photos {h['photos']} "
          f"({h['captioned']} with captions) | advertisements {h['ads']} | pages without articles {h['pages_without_articles']} | "
          f"{h['seconds_per_page']} s/page, {h['model_calls']} model calls\n"
          f"  page labels read {h['labels_read']} of {h['pages']} | page pointers {h['page_pointers']}, joined or linked {h['pointers_followed'] if h['page_pointers'] else '-'}%\n"
          f"  words broken at a ligature {h['split_words']} | text in no story {h['unassigned_text']}% | photos in no story {h['photos_in_no_story']} | sections {h['sections']}")
    if h["sections"] < 2 and h["pages"] > 8:
        print("  warning: a whole issue in one section: the profile's sections (or the running heads) are not being read")
    if h["page_pointers"] and not h["labels_read"]:
        print("  warning: pages point to other pages but no page label was read: pointers follow the file's page numbers, "
              "which advertisements and covers can shift")
    if h["flat_pages"] > 0.15 * h["pages"]:
        print(f"  warning: {h['flat_pages']} of {h['pages']} pages are one flat picture with text over it: no photos can "
              "be cut from them, whatever the profile says. Try another issue or source of this paper")
    stray = stray_faces(issue, loaded)
    if stray:
        print("  long text in no story, by face: " + ", ".join(f"{fam} {n}" for fam, n in stray.most_common(5)))
    eaten = eaten_headlines(prof, loaded)
    if eaten:
        print(f"  warning: the profile's pullquote or drop rule matches type at headline size ({', '.join(eaten)})")
    if args.list:
        for a in issue.articles:
            text = a.text
            print(f"  p{a.page:<2} {a.headline[:52]!r:56} {len(text):5d} chars | {text[:44]} … {text[-36:]}")
    if args.against:
        print(f"  compared with {args.against}:")
        for line in differences(parse.parse(args.pdf, profile.load(args.against), args.pages, args.model), issue):
            print("    " + line)
    if args.save:
        saved = baselines(json.loads(args.save.read_text())) if args.save.exists() else []
        args.save.write_text(json.dumps([x for x in saved if x.get("issue") != h["issue"]] + [h], indent=1) + "\n")
    if args.baseline:
        worse = drifted(h, json.loads(args.baseline.read_text()))
        print("  against the baseline: " + ("; ".join(worse) if worse else "no drift"))
        sys.exit(1 if worse else 0)


if __name__ == "__main__":
    main()
