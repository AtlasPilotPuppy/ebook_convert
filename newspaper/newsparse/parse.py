"""PDF -> typed blocks and articles: the pipeline for one page, then for the issue."""
import collections
import dataclasses
import re
import statistics
import time

from . import geometry as geo
from . import briefs, extract, group, jumps, media, model, notices, profile
from .lines import body_match, body_size, build, column_width, join, stack, text_of

STOP = group.STOP
BY = re.compile(r"(?i)^by\s+\S")
# a news agency named alone over a story signs it, in any English-language paper
WIRE = re.compile(r"(?i)^(reuters|(the )?associated press|agence france-presse|field level media|bloomberg news|"
                  r"tribune news service|press trust of india)$")
# the banner over the continuations of front-page stories
FROM_FRONT = re.compile(r"(?i)^[\W_]*from (?:page (?:one|1|a1)|the front(?: page)?)[\W_]*$")
# a dateline (a city in capitals, then a colon or a dash) opens a new story
DATELINE = re.compile(r"^[A-Z]{3,}[A-Za-z .,’'()-]{0,40}?\s?(:|—|–)")


@dataclasses.dataclass(eq=False)
class Block:
    type: str
    box: tuple
    text: str = ""
    article: object = None
    page: int = 0


@dataclasses.dataclass(eq=False)
class Article:
    page: int
    section: str
    headline: str = ""
    deck: list = dataclasses.field(default_factory=list)
    byline: str = ""
    paragraphs: list = dataclasses.field(default_factory=list)  # [(text, is a subheading)]
    images: list = dataclasses.field(default_factory=list)      # [{box, caption, credit, after_paragraph, page}]
    continues_to: str = None
    continued_from: str = None
    link: object = None          # the article a pointer that could not be joined leads to
    joined: bool = False
    tail_continues: str = None
    digest: str = ""             # the title of the digest column this short item belongs to
    slug: str = ""               # the words of the pointer lines, which often name the story
    label: str = ""              # a small title over a part with no headline, such as a jump keyword
    face: tuple = None           # (family, size) its text opens in
    blocks: list = dataclasses.field(default_factory=list)
    id: str = ""

    @property
    def text(self):
        return " ".join(p for p, _ in self.paragraphs)


@dataclasses.dataclass
class PageResult:
    num: int
    folio: str
    section: str
    width: float
    height: float
    blocks: list
    articles: list
    small: list = dataclasses.field(default_factory=list)  # the runs inside tables, to rebuild their rows
    printed: str = None   # the page label read off the page itself; folio may be counted from a neighbour


@dataclasses.dataclass
class Issue:
    pdf: str
    profile: str
    pages: dict
    articles: list
    seconds: float = 0.0
    model: str = "none"
    model_calls: int = 0

    @property
    def blocks(self):
        return [b for p in self.pages.values() for b in p.blocks]


def is_body(line, prof):
    if not body_size(line.fam, line.size, prof):
        return False
    if re.search(prof["body"], line.fam):
        return True
    # a line that is mostly bold names or italics is still story text if enough of it is in the body face
    return sum(len(r.text) for r in line.runs if re.search(prof["body"], r.fam)) >= 0.3 * len(line.text)


def is_head(line, prof):
    return line.size >= prof["head_min"] and bool(re.search(prof["head"], line.fam))


def is_jump_head(line, prof):
    """The small title, in capitals and a face of its own, that opens each part on a page of continuations."""
    return prof.face("jump_heads", line.fam, line.size) and line.text == line.text.upper() \
        and len(line.text.split()) <= 6 and any(c.isalpha() for c in line.text)


def byline_face(line, prof):
    """Is most of the line set in a byline face? A bold colon on a line of story text does not make it a byline."""
    total = sum(len(r.text.strip()) for r in line.runs)
    return 2 * sum(len(r.text.strip()) for r in line.runs if prof.face("byline_faces", r.fam, r.size)) > total


def opens_story(line, prof):
    """A dateline with story text after it: 'CITY: the first words'."""
    return bool(DATELINE.match(line.text) and not BY.match(line.text)
                and any(re.search(prof["body"], r.fam) for r in line.runs))


def byline_start(line, prof, colw, above):
    """Does this line open a byline? above: is there story text tight above it in its column?"""
    if opens_story(line, prof):
        return False
    face = byline_face(line, prof)
    # "by" and a name in bold, set in small capitals that are read as lower case
    if line.bold and line.text.startswith("by ") and len(line.text.split()) <= 6 and line.w < 0.92 * colw \
            and not re.search(r"[.!?;,]$", line.text):
        return True
    if WIRE.match(line.text) and not above and line.size <= prof["head_min"] + 1:
        return True
    words = line.text.split()
    name_like = (len(line.text) < 70 and not re.search(r"\d|[.!?;]$", line.text) and len(words) > 1
                 and sum(w[:1].isupper() for w in words) >= 0.6 * len(words))
    if prof["byline"] and re.search(prof["byline"], line.text):
        if face:
            return True
        if not BY.match(line.text):  # a bare name is a byline only where it stands apart from the text
            return not prof["byline_faces"] and not above and (line.bold or not re.search(prof["body"], line.fam))
    elif prof["byline"] and not BY.match(line.text):
        return False
    if BY.match(line.text) and len(line.text) < 90:
        # a sentence can start with "By" too: ask for names, or a face of its own
        return face or name_like and (line.w < 0.92 * colw or not re.search(prof["body"], line.fam))
    return bool(face and not above and len(line.text) < 80 and not re.search(r"[.!?]$", line.text)
                and re.search(r"[A-Za-z]{3}", line.text) and not STOP.search(line.text[-1:]))


def ledes(lines, body, prof, photos=()):
    """Bold opening words set as lines of their own: the sentence runs on from them into the story text below, in
    lower case there, or under a picture where the story starts."""
    low, high = prof["body_sizes"]
    taken, found = set(body), []
    bold = [l for l in lines if l not in taken and l.bold and low <= l.size <= high]
    for l in sorted(bold, key=lambda l: -l.y):  # from the bottom, so that a lede of several lines is followed up
        below = next((n for n in body + found if n.size == l.size and abs(n.x - l.x) <= 4
                      and 0.5 * l.h < n.y - l.y <= 1.4 * l.h), None)
        opening = below and l.w >= 0.75 * below.w and any(-4 <= l.y - p[3] <= 24 and geo.x_overlap(l.box, p) > 0 for p in photos)
        if below and not STOP.search(l.text) and (below in found or below.text[:1].islower() or opening):
            found.append(l)
    return found


def find_bylines(lines, prof, colw, body):
    found, used = [], set()

    def above(l):
        return any(b is not l and abs(b.x - l.x) < 0.3 * colw and -3 <= l.y - b.y2 < 2.2 * l.h
                   and not BY.match(b.text) for b in body)

    ordered = sorted(lines, key=lambda l: (l.y, l.x))
    for i, line in enumerate(ordered):
        if line in used or not byline_start(line, prof, colw, above(line)):
            continue
        block = [line]
        for n in ordered[i + 1:]:
            last = block[-1]
            if n.y - last.y2 > 0.9 * last.h:
                break
            if n in used or n.y < last.y + 0.4 * last.h or geo.x_overlap(n.box, geo.union(l.box for l in block)) <= 0 \
                    or abs(n.x - line.x) > 0.5 * colw and abs(n.cx - line.cx) > 0.25 * colw or is_head(n, prof):
                continue
            if opens_story(n, prof):
                break
            face = byline_face(n, prof)
            hanging = re.search(r"(,|\band|\bAND|&)$", last.text)
            more = (re.match(r"(and|AND)\s", n.text) or hanging or face
                    or "@" in n.text
                    or len(n.text) < 45 and n.text.isupper() and not (n in body and n.w > 0.7 * colw)
                    # the writer's paper or agency, set smaller under the name
                    or (n.fam == line.fam and n.size < line.size and abs(n.x - line.x) <= 6 and len(n.text) < 45
                        and n not in body and not re.search(r"[.!?]$", n.text))
                    or n.fam == line.fam and n.size == line.size
                    and (not re.search(prof["body"], n.fam)
                         # names stacked on one axis, each short of the column: the byline runs on
                         or line.w < 0.85 * colw and n.w < 0.85 * colw and abs(n.cx - line.cx) <= 6))
            if not more:
                break
            block.append(n)
            if len(block) >= 6:
                break
        used.update(block)
        text = ""
        for l in block:
            if "@" not in l.text:
                text = join(text, l.text)
        if text.startswith("by "):
            text = " ".join(w if w == "and" or w != w.lower() else w.capitalize() for w in text.split())
        if text.isupper():
            text = " ".join(w if w in ("II", "III") else w.capitalize() for w in text.split())
            text = text.replace(" And ", " and ")
        found.append(group.Byline(block, geo.union(l.box for l in block), text))
    return found, used


def is_banner(run, page, prof):
    """Is this a section's name set large in the middle of the head of a page, in a face of its own?"""
    words = run.text.split()
    return (page.num > 1 and run.y < 0.14 * page.height and run.size >= 1.4 * prof["head_min"]
            and abs(run.x + run.w / 2 - page.width / 2) < 0.06 * page.width
            and 0 < len(words) <= 4 and sum(c.isalpha() for c in run.text) >= 4 and not any(c.isdigit() for c in run.text)
            and "logo" not in run.fam.lower()
            and not re.search(prof["head"], run.fam) and not re.search(prof["body"], run.fam))


def banner_faces(pages, prof, house):
    """Families trusted to name a section: the paper's own, and any that does so on two pages or more."""
    seen = collections.Counter(fam for p in pages for fam in {r.fam for r in p.runs if is_banner(r, p, prof)})
    return {fam for fam, n in seen.items() if n >= 2 or media.stem(fam) in house}


def names_a_section(run, page, prof):
    """Large words at the very head of a page, not in a face that sets stories."""
    return (page.num > 1 and run.y < 0.09 * page.height and run.size >= 1.4 * prof["head_min"]
            and sum(c.isalpha() for c in run.text) >= 4 and not any(c.isdigit() for c in run.text)
            and len(run.text.split()) <= 4 and not re.search(r"(?i)logo|pi\d*$|dingbat", run.fam)
            and not re.search(prof["head"], run.fam) and not re.search(prof["body"], run.fam))


def running_faces(pages, prof):
    """Families the paper keeps for the names of its sections: large type found at the head of three or more pages,
    on few pages only lower down. The name can then be read wherever on the head it sits."""
    top, lower = collections.defaultdict(set), collections.defaultdict(set)
    for p in pages:
        for r in p.runs:
            if r.size >= 1.4 * prof["head_min"]:
                if names_a_section(r, p, prof):
                    top[r.fam].add(p.num)
                elif r.y >= 0.09 * p.height:
                    lower[r.fam].add(p.num)
    return {fam for fam, on in top.items() if len(on) >= 3 and len(on) >= 2 * len(lower[fam] - on)}


def second_faces(pages, prof, house, colw, need=8):
    """Families, beyond the profile's, that the paper also sets stories in: features often have a face of their own.
    The sign is layout, a long column of prose in the paper's own type at text size: justified lines all one width,
    or ragged ones (half as many again) mostly near the full width. -> {family: the sizes it does so at}; a size
    a little outside the profile's counts too, as a features or sports face is often cut smaller."""
    lo, hi = prof["body_sizes"]
    lo, hi = lo - 1.5, hi + 1.5
    best = collections.Counter()
    for page in pages:
        text = collections.defaultdict(list)
        for r in page.runs:
            if (lo <= r.size <= hi and 0.75 * colw <= r.w <= 1.5 * colw and media.stem(r.fam) in house
                    and not re.search(prof["body"], r.fam) and not re.search(prof["drop"], r.fam)
                    and not any(prof.face(k, r.fam, r.size) for k in ("caption_faces", "credit_faces", "byline_faces"))):
                text[r.fam, r.size].append(r)
        for (fam, size), runs in text.items():
            stacks = []
            for r in sorted(runs, key=lambda r: (r.y, r.x)):
                # indented lines sit off the column's edge and short ones are not here: allow a few missing
                at = next((s for s in stacks if abs(s[-1].x - r.x) <= 4 and 0 < r.y - s[-1].y <= 4.5 * r.h), None)
                stacks.append([r]) if at is None else at.append(r)
            for stacked in stacks:
                widths, text_ = [r.w for r in stacked], "".join(r.text for r in stacked)
                if sum(c.isdigit() for c in text_) > 0.08 * len(text_):
                    continue  # results and listings
                justified = max((sum(abs(v - w) <= 3 for v in widths) for w in widths), default=0)
                ragged = sum(v >= 0.8 * max(widths) for v in widths) * 2 // 3
                best[fam, size] = max(best[fam, size], justified, ragged)
    return {fam: sorted(s for f, s in best if f == fam and best[f, s] >= need)
            for fam in sorted({f for (f, _), n in best.items() if n >= need})}


def page_faces(page, prof, colw, images, need=10):
    """Faces that set a story on this page although the issue as a whole does not use them so: a long column of prose,
    in the face kept for captions with no picture beside it, or in a feature face of another house under a large
    headline. Layout outranks the list of faces. -> {family: {sizes}}"""
    lo, hi = prof["body_sizes"]
    text = collections.defaultdict(list)
    for r in page.runs:
        if (0.75 * colw <= r.w <= 1.5 * colw and not body_match(r, prof) and not re.search(prof["body"], r.fam)
                and not re.search(prof["drop"], r.fam) and not re.search(prof["head"], r.fam)
                and not any(prof.face(k, r.fam, r.size) for k in ("credit_faces", "byline_faces", "deck_faces"))
                and (prof.face("caption_faces", r.fam, r.size) or lo - 1.5 <= r.size <= hi + 1.5)):
            text[r.fam, r.size].append(r)
    titles = [r for r in page.runs if r.size >= 2 * prof["head_min"] and not re.search(prof["drop"], r.fam)]
    found = collections.defaultdict(set)
    for (fam, size), runs in text.items():
        stacks = []
        for r in sorted(runs, key=lambda r: (r.y, r.x)):
            at = next((s for s in stacks if abs(s[-1].x - r.x) <= 4 and 0 < r.y - s[-1].y <= 2.6 * r.h), None)
            stacks.append([r]) if at is None else at.append(r)
        for stacked in stacks:
            words = "".join(r.text for r in stacked)
            if len(stacked) < need or sum(c.isdigit() for c in words) > 0.1 * len(words):
                continue
            widest = max(r.w for r in stacked)
            if 2 * sum(r.w >= 0.85 * widest for r in stacked) < len(stacked):
                continue  # a list, not prose
            box = (min(r.x for r in stacked), stacked[0].y, max(r.x2 for r in stacked), stacked[-1].y2)
            if prof.face("caption_faces", fam, size):
                if any(geo.distance(box, i) <= 40 for i in images):
                    continue
            elif not any(-10 <= box[1] - t.y2 <= 300 and geo.x_overlap((t.x, t.y, t.x2, t.y2), box) > 0 for t in titles):
                continue
            found[fam].add(size)
    return dict(found)


def sibling_heads(pages, prof):
    """Cuts of a headline face that the profile missed, a condensed or display companion: they are named after it and
    set much larger than the smallest headline."""
    runs = [r for p in pages for r in p.runs]
    stems = {r.fam.split("-")[0] for r in runs if re.search(prof["head"], r.fam)}
    other = [prof["body"], prof["head"], prof["drop"]] + [prof["pullquote"]] * bool(prof["pullquote"])
    return sorted({r.fam for r in runs if r.size >= 2 * prof["head_min"] and len(r.text) > 1
                   and any(r.fam != s and r.fam.startswith(s) for s in stems)
                   and not any(re.search(p, r.fam) for p in other)})


def with_second_faces(prof, faces):
    wider = with_faces(prof, list(faces))
    if faces:
        wider = profile.Profile(wider)
        wider["second_faces"] = list(prof.get("second_faces", ())) + list(faces)
    lo, hi = prof["body_sizes"]
    sizes = {(f, s) for f, found in faces.items() for s in found if not lo <= s <= hi}
    if sizes:
        wider = profile.Profile(wider)
        wider["second_sizes"] = sizes | prof.get("second_sizes", set())
    return wider


def with_faces(prof, faces, key="body"):
    """The profile, with further families counted as story text (or, under another key, as headlines)."""
    if not faces:
        return prof
    wider = profile.Profile(prof)
    wider[key] = f"(?:{prof[key]})|^(?:{'|'.join(map(re.escape, faces))})$"
    return wider


def heavy_bars(shapes, colw):
    """Short thick bars, no wider than a column: too thick to be ruled lines."""
    return [s[:4] for s in shapes if s[4] == "fill" and 4 <= s[3] - s[1] <= 14 and 60 <= s[2] - s[0] <= 1.15 * colw]


def pull_quotes(lines, hrules, colw, prof, bars=()):
    """Callouts repeat a sentence of the story in display type between a pair of rules. -> (the lines of each, the
    rules that frame them). Neither is a headline, and the story's columns run through."""
    big = [l for l in lines if l.size > prof["body_sizes"][1] and l.w <= 1.2 * colw]
    found, used = [], []
    for block in stack(big, 0.8, lambda a, b: a.fam == b.fam and abs(a.size - b.size) <= 1):
        box, text = geo.union(l.box for l in block), text_of(block).strip()
        cx = (box[0] + box[2]) / 2

        def framing(lo, hi):
            return [h for h in hrules if lo <= h[1] <= hi and abs((h[0] + h[2]) / 2 - cx) <= 0.2 * colw
                    and h[2] - h[0] <= 1.15 * colw]

        above = max(framing(box[1] - 55, box[1] + 3), key=lambda h: h[1], default=None)
        # a sentence or more, set large between a rule and a heavy bar under it, is a callout however long the rules
        bar = min((b for b in bars if box[3] - 3 <= b[1] <= box[3] + 30 and abs((b[0] + b[2]) / 2 - cx) <= 0.2 * colw),
                  key=lambda b: b[1], default=None)
        barred = bool(above and bar) and len(block) >= 2 and text[-1:] in ".!?”\"’"
        below = bar if barred else min(framing(box[3] - 3, box[3] + 100), key=lambda h: h[1], default=None)
        if not above or not below:
            continue
        short = max(above[2] - above[0], below[2] - below[0]) <= 0.75 * colw
        quoted = text[:1] in "“\"‘" and text[-1:] in "”\"’"
        # under a headline, the same frame holds a deck
        titled = any(l.size > block[0].size and l not in block and geo.x_overlap(l.box, box) > 0
                     and -5 <= above[1] - l.y2 <= 40 for l in big)
        # over a smaller line on the same axis, past the rule, it is that story's headline and the line its deck
        decked = any(prof["body_sizes"][1] < l.size < block[0].size and abs(l.cx - cx) <= 0.1 * colw
                     and -3 <= l.y - below[1] <= 30 for l in big)
        if not barred and not quoted and (not short or titled or decked):
            continue
        left, right = min(above[0], below[0], box[0]) - 6, max(above[2], below[2], box[2]) + 6
        found.append([l for l in lines if left <= l.cx <= right and above[1] - 2 <= (l.y + l.y2) / 2 <= below[1]])
        used += [above] if barred else [above, below]
    return found + signed_quotes(lines, found, colw, prof), used


def signed_quotes(lines, known, colw, prof):
    """Callouts with no rules: a passage wholly in quotation marks, set large, with the speaker named under it on the
    same axis."""
    taken = {l for q in known for l in q}
    big = [l for l in lines if l not in taken and l.size > prof["body_sizes"][1] and l.w <= 2.3 * colw]
    found = []
    for block in stack(big, 0.8, lambda a, b: a.fam == b.fam and abs(a.size - b.size) <= 1):
        box, text = geo.union(l.box for l in block), text_of(block).strip()
        if len(block) < 2 or text[:1] not in "“\"‘" or text[-1:] not in "”\"’":
            continue
        width, cx = box[2] - box[0], (box[0] + box[2]) / 2
        name = next((l for l in lines if l not in taken and l.size < block[0].size and -3 <= l.y - box[3] <= 45
                     and abs(l.cx - cx) <= 0.08 * width and l.w <= 0.6 * width and not BY.match(l.text)
                     and not STOP.search(l.text)), None)
        if name:
            found.append(block + [name])
    return found


def neighbours(line, body, colw, hrules=()):
    """(story text tight above, story text close below) in the same column, with no ruled line between"""
    def ruled(a, b):
        return any(h[0] - 4 <= line.cx <= h[2] + 4 and a - 1 <= h[1] <= b + 1 for h in hrules)

    column = [b for b in body if b is not line and min(b.x2, line.x2) - max(b.x, line.x) > 0.25 * min(b.w, line.w)
              and abs(b.x - line.x) < 0.6 * colw]
    up = max((b for b in column if -0.6 * line.h <= line.y - b.y2 < 2.4 * line.h), key=lambda b: b.y, default=None)
    down = min((b for b in column if -0.6 * line.h <= b.y - line.y2 < 2.4 * line.h), key=lambda b: b.y, default=None)
    if up and ruled(up.y2, line.y):
        up = None
    if down and ruled(line.y2, down.y):
        down = None
    return up, down


def carried_over(line, prof, starts):
    """Is this high line the headline of a story carried over from another page, rather than the running head?
    starts: the "continued from" lines."""
    if re.fullmatch(prof["sections"], line.text, re.I):
        return False
    return is_head(line, prof) and line.size >= 1.5 * prof["head_min"] \
        or line.size >= prof["head_min"] and under_it(line.box, starts, line.h)


def under_it(box, starts, reach):
    return any(-0.25 * (box[3] - box[1]) <= j.y - box[3] <= reach and geo.x_overlap(j.box, box) > 0 for j in starts)


def runs_into(box, body, colw):
    """Does the column to the left of box break off mid-sentence, below box's top? Then the sentence carries on
    under box, and box is a subheading at the head of a column, not the headline of a new story."""
    left = [b for b in body if 0.6 * colw < box[0] - b.x < 1.4 * colw and b.y > box[1]]
    return bool(left) and not STOP.search(max(left, key=lambda b: b.y).text)


def framed(box, hrules, colw):
    """Is this short piece of display type shut in by a short rule above and another below?"""
    cx = (box[0] + box[2]) / 2

    def rule(lo, hi):
        return any(lo <= h[1] <= hi and h[0] - 4 <= cx <= h[2] + 4 and h[2] - h[0] <= 1.15 * colw for h in hrules)

    return box[2] - box[0] <= colw and rule(box[1] - 30, box[1] + 3) and rule(box[3] - 3, box[3] + 30)


def make_headings(head_lines, deck_lines, body, bylines, prof, colw, page, hrules, starts=()):
    """-> ([Heading], lines that turned out to be subheadings, lines that are neither)"""
    blocks = stack(head_lines, 0.7, lambda a, b: abs(a.size - b.size) <= 2 and media.stem(a.fam) == media.stem(b.fam))
    mains, subs, other, smaller = [], [], [], []
    candidates = []
    for b in blocks:
        box, text = geo.union(l.box for l in b), text_of(b)
        size = max(l.size for l in b)
        pointer = next((j for j in starts if under_it(box, [j], 1.5 * (box[3] - box[1]))), None)
        if (sum(c.isalnum() for c in text) < (1 if pointer else 3) or re.fullmatch(prof["sections"], text, re.I) or re.search(prof["skip_head"], text)
                or page.num == 1 and len(b) == 1 and box[1] < 0.1 * page.height and box[2] - box[0] > 0.55 * page.width
                and size > 3 * prof["head_min"]):
            other += b
            continue
        if pointer:  # a jump head is often one short word: it heads the whole column its pointer opens
            box = (box[0], box[1], max(box[2], pointer.x2, box[0] + colw), box[3])
        candidates.append(group.Heading(b, box, text, size, end=box[3]))
    for h in sorted(candidates, key=lambda h: (h.box[1], h.box[0])):
        if all(is_jump_head(l, prof) for l in h.lines):  # small and often mid-column, but it opens a part of its own
            h.opens = True
            mains.append(h)
            continue
        width = h.box[2] - h.box[0]
        narrow = width <= 1.3 * colw
        signed = any(abs(b.box[0] - h.box[0]) < 0.5 * colw and -3 <= b.box[1] - h.box[3] < 90 for b in bylines)
        up, _ = neighbours(h.lines[0], body, colw, hrules)
        _, down = neighbours(h.lines[-1], body, colw, hrules)
        opens = bool(down and DATELINE.match(down.text))
        if narrow and not signed and not opens and h.size <= 1.5 * prof["body_sizes"][1] and down \
                and (up or runs_into(h.box, body, colw)):
            subs += h.lines  # a small heading with story text on both sides, or a sentence running round it
            continue
        # display type, or type over a "continued from" line, is a headline whatever the columns beside it do
        quiet = h.size < 2 * prof["head_min"] and not under_it(h.box, starts, 1.5 * (h.box[3] - h.box[1]))
        if narrow and quiet and not signed and up and down and not STOP.search(up.text) \
                and (up.text.endswith("-") or down.text[:1].islower()):
            other += h.lines  # a sentence runs straight past it: a pull quote
            continue
        smaller.append((h, signed))
    for h, signed in smaller:
        set_as_deck = any(prof.face("deck_faces", l.fam, l.size) for l in h.lines)
        parent = None
        boxed = framed(h.box, hrules, colw)
        for m in sorted(mains, key=lambda m: -m.box[3]):
            # a headline set ragged is narrower than its column, and a centred deck may stick out on both sides
            within = h.box[0] >= m.box[0] - 15 and h.box[2] <= max(m.box[2], m.box[0] + colw) + 15
            centred = abs(h.box[0] + h.box[2] - m.box[0] - m.box[2]) < 0.24 * colw \
                and h.box[2] - h.box[0] <= 1.1 * (m.box[2] - m.box[0])
            if not (-5 <= h.box[1] - m.end <= 90 and (within or centred)):
                continue
            aligned = abs(h.box[0] - m.box[0]) < 0.12 * colw or abs(h.box[0] + h.box[2] - m.box[0] - m.box[2]) < 0.24 * colw
            # a smaller heading under a headline is its deck, unless it has a byline of its own and reads as a headline
            # directly under it on the same axis, a headline that would leave the one above with no story is its deck
            bare = h.size <= 0.75 * m.size and aligned and h.box[1] - m.end <= 30
            # a small label between two rules under a headline (a score, a place) is its kicker
            if bare or boxed and h.size <= 0.65 * m.size and h.box[1] - m.end <= 40 or set_as_deck and h.size < m.size or h.size <= 0.65 * m.size and aligned or h.size <= 0.8 * m.size and not signed:
                parent = m
                break
        if parent:
            parent.decks.append(h.lines)
            parent.end = max(parent.end, h.box[3])
        else:
            mains.append(h)
    for d in sorted(stack(deck_lines, 0.9, lambda a, b: a.fam == b.fam and abs(a.size - b.size) <= 1), key=lambda d: d[0].y):
        box = geo.union(l.box for l in d)
        above = [m for m in mains if m.box[0] - 15 <= (box[0] + box[2]) / 2 <= m.box[2] + 15
                 and -5 <= box[1] - m.end <= 110 and d[0].size < m.size]
        if above:
            parent = max(above, key=lambda m: m.box[3])
            parent.decks.append(d)
            parent.end = max(parent.end, box[3])
        else:
            other += d
    for b in sorted(bylines, key=lambda b: b.box[1]):
        cx = (b.box[0] + b.box[2]) / 2
        above = [m for m in mains if m.box[0] - 15 <= cx <= m.box[2] + 15 and -5 <= b.box[1] - m.end <= 130]
        if above:
            parent = max(above, key=lambda m: m.box[3])
            parent.bylines.append(b)
            parent.end = max(parent.end, b.box[3])
    return mains, subs, other


def paragraphs(lines, colw):
    """One column -> [(text, is a subheading, first line)]; a first-line indent or a gap starts a paragraph."""
    left = statistics.mode([round(l.x) for l in lines if not l.sub] or [round(lines[0].x)])
    out, cur, first, prev = [], "", None, None
    for l in sorted(lines, key=lambda l: (l.y, l.x)):
        if l.sub:
            if cur:
                out.append((cur, False, first))
            if out and out[-1][1] and prev is not None and prev.sub:
                out[-1] = (join(out[-1][0], l.text), True, out[-1][2])
            else:
                out.append((l.text, True, l))
            cur, prev = "", l
            continue
        indented = 5 <= l.x - left <= 45 and (prev is None or l.x - prev.x >= 5)
        gap = prev is not None and l.y - prev.y2 > 0.8 * l.h
        if cur and (indented or gap and STOP.search(cur)):
            out.append((cur, False, first))
            cur = ""
        if not cur:
            first = l
        cur = join(cur, l.text)
        prev = l
    if cur:
        out.append((cur, False, first))
    return out


def story_paragraphs(story, colw):
    """-> [(text, is a subheading)], [(line, paragraph number)] in reading order"""
    paras, placed = [], []
    for f in story.frames:
        ps = paragraphs(f.lines, colw)
        left = statistics.mode([round(l.x) for l in f.lines if not l.sub] or [round(f.x)])
        starts = {id(p[2]): i for i, p in enumerate(ps)}
        base = len(paras)
        if ps and paras and not ps[0][1] and not paras[-1][1]:
            indented = 5 <= ps[0][2].x - left <= 45
            if ps[0][0][:1].islower() or not STOP.search(paras[-1][0]) and not (indented and paras[-1][0][-1:] == ","):
                paras[-1] = (join(paras[-1][0], ps[0][0]), False)
                ps = ps[1:]
                base -= 1
        paras += [(t, sub) for t, sub, _ in ps]
        current = 0
        for l in sorted(f.lines, key=lambda l: (l.y, l.x)):
            current = starts.get(id(l), current)
            placed.append((l, max(0, base + current)))
    return paras, placed


def parts(story):
    boxes = [f.box for f in story.frames]
    if story.head:
        boxes += [story.head.box] + [geo.union(l.box for l in d) for d in story.head.decks]
    return boxes


def divided(a, b, hrules, vrules):
    """Does a ruled line run between two boxes?"""
    if geo.y_overlap(a, b) <= 0:
        top, bottom = (a, b) if a[1] < b[1] else (b, a)
        left, right = max(a[0], b[0]), min(a[2], b[2])
        if right > left:
            mid = (left + right) / 2
            return any(h[0] <= mid <= h[2] and top[3] - 2 <= h[1] <= bottom[1] + 2 and h[2] - h[0] > 0.8 * (right - left)
                       for h in hrules)
    if geo.x_overlap(a, b) <= 0:
        first, second = (a, b) if a[0] < b[0] else (b, a)
        low, high = max(a[1], b[1]), min(a[3], b[3])
        if high > low:
            return any(first[2] - 2 <= v[0] <= second[0] + 2 and min(v[3], high) - max(v[1], low) > 0.5 * (high - low)
                       for v in vrules)
    return False


def set_into(box, frames):
    """Is this byline set between two pieces of a story's column, the text running over and under it?"""
    column = [f for f in frames if geo.x_overlap(f.box, box) > 0.5 * (box[2] - box[0])]
    return any(-5 <= box[1] - f.y2 <= 60 for f in column) and any(-5 <= f.y - box[3] <= 60 for f in column)


def picture_items(headings, photos, captions, hrules, prof):
    """A headline over (or under) a photograph whose caption ends in the page of the whole story, with no text of
    its own on this page. -> [(heading, photo index, page label)]"""
    found, taken = [], set()
    for h in headings:
        for i, photo in enumerate(photos):
            cap = sorted(captions.get(i, []), key=lambda l: (l.y, l.x))
            ref = re.search(prof["brief_ref"], text_of(cap)) if cap and i not in taken else None
            if not ref or geo.x_overlap(h.box, photo) <= 0.5 * (h.box[2] - h.box[0]):
                continue
            below = max([photo[3]] + [l.y2 for l in cap])
            if not (-5 <= photo[1] - h.box[3] <= 60 or -5 <= h.box[1] - below <= 60):
                continue
            if divided(h.box, photo, hrules, []):
                continue
            found.append((h, i, jumps.label(ref.group(1))))
            taken.add(i)
            break
    return found


def lone_pictures(headings, photos, captions, stories, pointers, hrules, colw, prof):
    """A headline set over a photograph and its caption with no story of its own: the picture is the item.
    -> [(heading, photo index, page label or None: from a "story on page N" line under the caption)]"""
    found, taken = [], set()
    for h in headings:
        for i, photo in enumerate(photos):
            cap = captions.get(i)
            # smaller type is a kicker or a label, and a web address is the paper advertising itself
            if not cap or i in taken or h.decks or h.bylines or h.size < 1.5 * prof["head_min"] \
                    or re.search(r"(?i)\.com\b|www\.", h.text):
                continue
            below = max(l.y2 for l in cap)
            wide = photo[2] - photo[0]
            if not (-5 <= photo[1] - h.box[3] <= 45 and geo.x_overlap(h.box, photo) > 0.7 * (h.box[2] - h.box[0])
                    and h.box[2] - h.box[0] >= 0.4 * wide and min(l.y for l in cap) >= photo[3] - 5):
                continue
            # columns under the caption or beside the picture with no headline, or under nothing but a deck, are its own
            if divided(h.box, photo, hrules, []) or any(
                    (not s.head or s.head.size <= 0.6 * h.size)
                    and (-5 <= f.y - below <= 400 and geo.x_overlap(f.box, photo) > 0.3 * colw
                         or geo.y_overlap(f.box, photo) > 40 and max(f.x - photo[2], photo[0] - f.x2) <= 40)
                    for s in stories for f in s.frames):
                continue
            to = next((target for kind, target, line, _ in pointers
                       if kind == "out" and -2 * line.h <= line.y - below <= 40 and geo.x_overlap(line.box, photo) > 0), None)
            found.append((h, i, to))
            taken.add(i)
            break
    return found


def names(text):
    return {w.lower() for w in re.findall(r"\b[A-Z][a-z]{3,}\b", text)}


def enclosed(photo, page, lines, stories, taken):
    """A picture in a printed box with text of its own that is no story's (a boxed notice) belongs to no story
    outside the box. -> the stories it may go to, or None where no box says"""
    total = page.width * page.height
    boxes = [s[:4] for s in page.shapes if s[4] == "stroke" and geo.centre_in(photo, s[:4])
             and 2 * geo.area(photo) <= geo.area(s[:4]) <= 0.5 * total]
    if not boxes:
        return None
    box = min(boxes, key=geo.area)
    if sum(len(l.text) for l in lines if l not in taken and geo.centre_in(l.box, box)) < 200:
        return None
    return [i for i, s in enumerate(stories) if any(geo.centre_in(b, box) for b in parts(s))]


def choose_story(photo, caption_box, caption, stories, texts, hrules, vrules, allowed=None):
    """Index of the story a photograph illustrates, or None. allowed: the only stories it may be."""
    whole = geo.union([photo] + ([caption_box] if caption_box else []))
    called = names(caption)
    best = None
    for i, s in enumerate(stories):
        if allowed is not None and i not in allowed:
            continue
        boxes = parts(s)
        near = min(boxes, key=lambda b: geo.distance(whole, b))
        score = geo.distance(whole, near) + 400 * divided(whole, near, hrules, vrules)
        if s.head:
            h = s.head.box
            gap = min(abs(h[1] - whole[3]), abs(whole[1] - h[3]))
            if geo.x_overlap(h, photo) > 0.5 * (photo[2] - photo[0]) and gap < 140 and not divided(whole, h, hrules, vrules):
                score -= 70
        if geo.centre_in(photo, geo.union(boxes)):
            score -= 80
        score -= 40 * min(3, len(called & names(texts[i] + " " + (s.head.text if s.head else ""))))
        if best is None or score < best[0]:
            best = (score, i)
    return best[1] if best and best[0] < 350 else None


def carried_columns(stories, jumped, height, colw, hrules):
    """A story carried over to this page may go on in columns that begin lower, under its pictures. When its column
    runs to the foot of the page, take the columns to its right that have no headline and no rule across them."""
    wide = [h for h in hrules if h[2] - h[0] > 1.35 * colw]
    for s in [s for s in stories if s in jumped and s.head]:
        first = s.frames[0]
        if max(f.y2 for f in s.frames) < 0.9 * height:
            continue
        for t in [t for t in stories if t is not s and not t.head and t not in jumped]:
            top, left = min(f.y for f in t.frames), min(f.x for f in t.frames)
            cx = t.frames[0].cx
            if left > first.x + 0.5 * colw and top > s.head.box[1] \
                    and not any(h[0] <= cx <= h[2] and s.head.box[3] < h[1] < top for h in wide):
                s.frames = group.reading_order(s.frames + t.frames, colw)
                stories.remove(t)


def jumped_columns(stories, jumped, headings, colw, hrules):
    """On a page of continuations a jump head has every column of its ruled region: the columns to its right that
    have no headline, short of the next headline and of any wide rule."""
    wide = [h for h in hrules if h[2] - h[0] > 1.35 * colw]

    def ruled(x, a, b):
        return any(h[0] <= x <= h[2] and min(a, b) + 2 < h[1] < max(a, b) - 2 for h in wide)

    for s in [s for s in stories if s in jumped and s.head]:
        head = s.head.box

        def mine(f):
            if f.x < head[0] + 0.5 * colw or ruled(f.cx, head[3], f.y) or ruled(f.cx, head[1], f.y):
                return False
            # past another headline the columns are that one's
            return not any(m is not s.head and head[0] + 0.5 * colw < m.box[0] <= f.x + 0.5 * colw
                           and m.box[1] <= f.y2 and not ruled(f.cx, m.box[3], f.y) for m in headings)

        more = [t for t in stories if t is not s and not t.head and t not in jumped and all(map(mine, t.frames))]
        for t in more:
            stories.remove(t)
        if more:  # they follow what the head already has
            s.frames = s.frames + group.reading_order([f for t in more for f in t.frames], colw)


def adopt_headlines(stories, lines, prof, colw, hrules):
    """A long column group with no headline takes the large type set straight above it, whatever its face."""
    used = {l for s in stories for f in s.frames for l in f.lines}
    used |= {l for s in stories if s.head for l in s.head.lines + [x for d in s.head.decks for x in d]}

    display = [l for l in lines if l.size >= prof["head_min"]]

    def doubled(l):
        """Type drawn twice over itself, as outlined lettering is: what is read from it is debris."""
        return any(o is not l and geo.overlap(o.box, l.box) > 0.4 * geo.area(l.box) for o in display)

    large = [l for l in display if l not in used and sum(map(str.isalpha, l.text)) >= 3
             and not re.search(prof["drop"], l.fam) and not prof_pull(l, prof)]
    blocks = [b for b in stack(large, 0.7, lambda a, b: abs(a.size - b.size) <= 2) if not any(map(doubled, b))]
    for s in stories:
        if s.head or sum(len(l.text) for f in s.frames for l in f.lines) < 600:
            continue
        first = s.frames[0]
        span = geo.union(f.box for f in s.frames)
        near = []
        for b in blocks:
            box, text = geo.union(l.box for l in b), text_of(b)
            if not (-5 <= first.y - box[3] <= 200 and geo.x_overlap(box, span) > 0.5 * min(box[2] - box[0], first.x2 - first.x)
                    and box[0] >= span[0] - 0.5 * colw) or len(text) > 150 or text[:1] in "“\"":
                continue
            cx = first.cx
            if any(h[0] <= cx <= h[2] and box[3] < h[1] < first.y - 2 and h[2] - h[0] > 1.35 * colw for h in hrules) \
                    or any(f.x - 6 <= cx <= f.x2 + 6 and box[3] < f.y < first.y - 2 for t in stories if t is not s
                           for f in t.frames):
                continue
            near.append((first.y - box[3], box, text, b))
        if near:
            _, box, text, b = min(near, key=lambda n: n[0])
            s.head = group.Heading(b, box, text, max(l.size for l in b), end=box[3])
            blocks.remove(b)


def consult_model(stories, pending_out, pending_in, colw, scorer):
    """Stories that stop mid-sentence with nowhere to go, and columns with no headline: ask the model."""
    def text(s):
        return story_paragraphs(s, colw)[0]

    tails = [s for s in stories if s.frames and s not in pending_out and not STOP.search(s.frames[-1].lines[-1].text)]
    for tail in tails:
        if tail not in stories:
            continue
        end = tail.frames[-1]
        orphans = [s for s in stories if s is not tail and not s.head and s not in pending_in
                   and (s.frames[0].x > end.x - 0.5 * colw or s.frames[0].y > end.y2)]
        if not orphans:
            continue
        # later columns of other stories are known not to follow: they make the margin mean something
        others = [f for s in stories if s is not tail and s not in orphans for f in s.frames[1:]]
        others.sort(key=lambda f: abs(f.x - end.x - colw) + abs(f.y - end.y))
        starts = [text_of(s.frames[0].lines[:4]) for s in orphans[:6]] + [text_of(f.lines[:4]) for f in others[:4]]
        if len(starts) < 2:
            starts.append("The company said it would not comment on the matter.")
        query = " ".join(p for p, _ in text(tail))[-400:]
        scores = scorer.ask(query, [s[:200] for s in starts])
        if not scores:
            return
        ranked = sorted(range(len(scores)), key=lambda i: -scores[i])
        if ranked[0] < min(len(orphans), 6) and scores[ranked[0]] - scores[ranked[1]] >= model.MARGIN:
            found = orphans[ranked[0]]
            tail.frames += found.frames
            stories.remove(found)


# the running head of a page of sold notices
SOLD_HEAD = re.compile(r"\bCLASSIFIED\b|(?<!DEATH )\bNOTICES\b")


def sold_page(lines, height, prof):
    """The lines under the running head of a page that calls itself classified and carries next to no story text."""
    top = [l for l in lines if l.y2 <= 0.055 * height]
    if not any(SOLD_HEAD.search(l.text) for l in top):
        return []
    rest = [l for l in lines if l.y2 > 0.055 * height]
    story = sum(len(l.text) for l in rest if body_match(l.runs[0], prof))
    return rest if story < 0.1 * sum(len(l.text) for l in rest) else []


def parse_page(page, prof, house, issue_colw, scorer, banners=(), running_heads=(), trace=None):
    colw = column_width(page.runs, prof) or issue_colw
    total = page.width * page.height
    blocks = []

    def block(kind, box, text="", article=None):
        blocks.append(Block(kind, tuple(box), text, article, page.num))

    images = media.merged_images(page)
    mine = page_faces(page, prof, colw, images)
    if mine:
        prof = with_second_faces(prof, mine)
        house = house | {media.stem(f) for f in mine}
    hr, vr = group.rules(page.shapes)
    lines = build(page.runs, prof, colw, vr)
    for l in lines:
        l.obj = page.objects.get(l.order)
    if trace:
        trace.lines(page.num, colw, mine, images, hr, vr, lines)
    sold = media.classified(lines, prof)
    listed, face = notices.find(lines, prof, colw, hr)
    if listed:  # their face is the paper's own on this page, and their lines are spoken for
        house = house | {media.stem(face)}
    named = {l for n in listed for column in [[n.name]] + n.columns for l in column}
    ads = media.advertisements(page, lines, images, prof, house, colw, named)
    for a in ads:
        block("ad", a)
    listed = [n for n in listed if not any(geo.centre_in(n.name.box, a) for a in ads)]
    lines = [l for l in lines if not any(geo.centre_in(l.box, a) for a in ads)]
    photos = media.photographs(page, lines, images, ads, prof)
    hr, vr = group.rules(page.shapes, ads + photos)
    lines = [l for l in lines if l not in named]

    head_zone = (0.02 if page.num == 1 else 0.045) * page.height
    starts = [l for l in lines if (found := jumps.find(l, prof)) and found[0] == "in"]
    running = [l for l in lines if l.y2 <= head_zone and not carried_over(l, prof, starts)]
    top = max(head_zone, 0.055 * page.height)
    # a page number set as a tall numeral in an outer corner starts in the running head and hangs below it
    numerals = [l for l in lines if l.y <= top < l.y2 and re.fullmatch(r"\d{1,3}", l.text)
                and (l.x < 0.1 * page.width or l.x2 > 0.9 * page.width)]
    fol, section = jumps.folio([l for l in lines if l.y2 <= top] + numerals, page.width, prof)
    if fol:
        running += [l for l in numerals if l not in running]
    for l in running:
        block("section", l.box, l.text)
    lines = [l for l in lines if l not in running]
    named_head = sorted((r for r in page.runs if r.fam in running_heads and names_a_section(r, page, prof)),
                        key=lambda r: (r.y, r.x))
    if named_head:
        section = " ".join(named_head[0].text.split()).upper()
        for l in [l for l in lines if named_head[0] in l.runs]:
            block("section", l.box, l.text)
            lines.remove(l)
    rest = sold_page(running + lines, page.height, prof)
    if rest:  # legal and classified notices are sold space, to be left out with the advertisements
        for a in media.columns_in(geo.union(l.box for l in rest), rest):
            block("ad", a)
        lines, photos = [l for l in lines if l not in rest], []
    if not section:
        banner = next((l for l in lines if l.fam in banners and is_banner(l, page, prof)), None)
        if banner:
            section = " ".join(banner.text.split()).upper()
            block("section", banner.box, banner.text)
            lines = [l for l in lines if l is not banner]

    for l in [l for l in lines if FROM_FRONT.match(l.text) and l.size > prof["body_sizes"][1]]:
        block("section", l.box, l.text)
        lines.remove(l)

    pointers, rest = [], []  # (kind, label, line, stayed in the text)
    for l in lines:
        found = jumps.find(l, prof)
        if not found:
            rest.append(l)
            continue
        kind, target, left = found
        block(f"jump_{kind}", l.box if not left else (max(l.x, l.x2 - 90), l.y, l.x2, l.y2), l.text)
        if left:
            l.text = left
            rest.append(l)
        pointers.append((kind, target, l, bool(left)))
    lines = rest

    digest, used = briefs.find(lines, prof, colw)
    lines = [l for l in lines if l not in used]

    quotes, frames = pull_quotes(lines, hr, colw, prof, heavy_bars(page.shapes, colw))
    for q in quotes:
        block("other", geo.union(l.box for l in q), text_of(q))
    lines = [l for l in lines if not any(l in q for q in quotes)]
    hr = [h for h in hr if h not in frames]

    captions, credits = media.captions(lines, photos, prof, colw)
    for box, text in page.vertical:
        if any(geo.centre_in(box, a) for a in ads):
            continue
        near = [(geo.distance(box, p), i) for i, p in enumerate(photos)
                if geo.y_overlap(box, p) > 0 and geo.distance(box, p) <= 22]
        if media.is_credit_text(text) and near:
            i = min(near)[1]
            credits[i].append(media.side_line(box, text))
        else:
            block("other", box, text)
    used = {l for group_ in (captions, credits) for ls in group_.values() for l in ls}
    for i, ls in captions.items():
        for b in stack(ls, 1.0):
            block("caption", geo.union(l.box for l in b), text_of(b))
    for i, ls in credits.items():
        block("credit", geo.union(l.box for l in ls), text_of(ls))
    lines = [l for l in lines if l not in used]

    tables = media.tables(page, lines, ads, photos, prof)
    if sold:  # listings are advertisements, to be left out with the rest of them
        more = media.classified_ads(page, lines, tables, ads)
        for a in more:
            block("ad", a)
        photos = [p for p in photos if not any(geo.centre_in(p, a) for a in more)]
        lines = [l for l in lines if not any(geo.centre_in(l.box, a) for a in more)]
        tables = []
    for t in tables:
        block("table", t)
    lines = [l for l in lines if not (not is_head(l, prof) and not is_body(l, prof) and any(geo.centre_in(l.box, t) for t in tables))]

    body = [l for l in lines if is_body(l, prof) and l.w <= 2.4 * colw]
    lede = ledes(lines, body, prof, photos)
    body += lede
    bylines, signed = find_bylines([l for l in lines if l not in lede], prof, colw, body)
    lines = [l for l in lines if l not in signed]
    body = [l for l in body if l not in signed]

    heads = [l for l in lines if l not in body and not prof_pull(l, prof)
             and (is_head(l, prof) or is_jump_head(l, prof)
                  or l.size >= prof["head_min"] and under_it(l.box, starts, 1.5 * l.h))]
    low, high = prof["body_sizes"]
    decks = [l for l in lines if l not in body and l not in heads
             and (prof.face("deck_faces", l.fam, l.size)
                  or re.search(prof["head"], l.fam) and high < l.size < prof["head_min"])]
    headings, subs, spare = make_headings(heads, decks, body, bylines, prof, colw, page, hr, starts)
    taken = set(body) | set(heads) | set(decks)
    # short items set in a bold text face: the lines just over a dateline are a headline of their own
    loose = [l for l in lines if l not in taken and l.bold and l.w <= 1.15 * colw and low <= l.size <= prof["head_min"] + 4
             and not l.text.endswith("/")]
    for b in stack(loose, 0.5, lambda x, y: x.fam == y.fam and x.size == y.size):
        _, down = neighbours(b[-1], body, colw, hr)
        if len(b) <= 4 and down and DATELINE.match(down.text):
            box = geo.union(l.box for l in b)
            headings.append(group.Heading(b, box, text_of(b), b[0].size, end=box[3]))
            taken.update(b)
    # a second face heads its own columns in its bold companion, a little under the profile's headline size
    second = {f.split("-")[0] for f in prof.get("second_faces", ())}
    bold = [l for l in lines if l not in taken and l.bold and l.fam.split("-")[0] in second and l.w <= 1.15 * colw
            and high + 2 <= l.size < prof["head_min"]]
    for b in stack(bold, 0.5, lambda x, y: x.fam == y.fam and x.size == y.size):
        up, _ = neighbours(b[0], body, colw, hr)
        _, down = neighbours(b[-1], body, colw, hr)
        if len(b) <= 4 and down and down.fam.split("-")[0] in second and not up:
            box = geo.union(l.box for l in b)
            headings.append(group.Heading(b, box, text_of(b), b[0].size, end=box[3]))
            taken.update(b)
    # names in other faces and subheadings between lines of a column belong to the story
    for l in lines:
        if l in taken or not low <= l.size <= prof["head_min"] + 4 or l.w > 1.15 * colw or prof_pull(l, prof):
            continue
        up, down = neighbours(l, body, colw, hr)
        if up and down and abs(up.x - l.x) < 0.25 * colw:
            if STOP.search(up.text) and not STOP.search(l.text) and l.w < 0.9 * colw:
                subs.append(l)
            elif l.size <= high:
                body.append(l)
            taken.add(l)
    usual = statistics.median_low([l.size for l in body]) if body else low
    for l in subs:
        l.sub, l.size = True, usual
        body.append(l)

    stories = group.group(headings, body, colw, hr, vr) if body else []
    if trace:
        trace.grouped(page.num, headings, stories)
    for n in listed:
        head = group.Heading([n.name], n.name.box, n.name.text, n.name.size, end=n.name.y2)
        frames = []
        for column in filter(None, n.columns):
            frames.append(group.Frame(column[0]))
            frames[-1].lines = column
            frames[-1].settle()
        headings.append(head)
        stories.append(group.Story(head, frames))
    stories.sort(key=lambda s: (s.frames[0].y, s.frames[0].x))

    # which story does each pointer belong to?
    out_of, into = {}, {}
    for kind, target, line, stayed in pointers:
        best = None
        for s in stories:
            if stayed and any(line in f.lines for f in s.frames):
                best = (0, s)
                break
            boxes = [f.box for f in s.frames] + ([s.head.box] if s.head and kind == "in" else [])
            for b in boxes:
                if geo.x_overlap(b, line.box) <= 0.3 * line.w:
                    continue
                gap = line.y - b[3] if kind == "out" else b[1] - line.y2
                if -2 * line.h <= gap <= (90 if kind == "out" else 220) and (best is None or abs(gap) < best[0]):
                    best = (abs(gap), s)
        if best:
            (out_of if kind == "out" else into)[best[1]] = (target, line.text)
    carried_columns(stories, into, page.height, colw, hr)
    jumped_columns(stories, into, headings, colw, hr)
    adopt_headlines([s for s in stories if s not in into], lines, prof, colw, hr)
    if scorer is not None and scorer.tier != "none":
        consult_model(stories, out_of, into, colw, scorer)

    texts, placed, paras = [], [], []
    for s in stories:
        p, where = story_paragraphs(s, colw)
        paras.append(p)
        placed.append(where)
        texts.append(" ".join(t for t, _ in p))
    keep = []
    for i, s in enumerate(stories):
        n = len(texts[i])
        if n >= 100 or s.head and n >= 25 or s in out_of or s in into:
            keep.append(i)
    stories, texts, placed, paras = ([x[i] for i in keep] for x in (stories, texts, placed, paras))
    if trace:
        trace.final(page.num, stories)

    articles = []
    for i, s in enumerate(stories):
        a = Article(page.num, section or "", paragraphs=paras[i])
        head = s.head
        a.face = (s.frames[0].lines[0].fam, s.frames[0].lines[0].size)
        if not head:  # a small bold title straight over the column: the word a jump head is known by
            f = s.frames[0]
            a.label = " ".join(l.text for l in lines if l.bold and len(l.text.split()) <= 6 and l.w <= 1.1 * colw
                               and abs(l.x - f.x) <= 0.3 * colw and -3 <= f.y - l.y2 <= 1.5 * l.h)
        elif all(is_jump_head(l, prof) for l in head.lines):
            a.label = head.text
        signs = list(head.bylines) if head else []
        for b in bylines:  # a byline just over the story's first column
            f = s.frames[0]
            if b not in signs and (abs(b.box[0] - f.x) < 0.5 * colw and -5 <= f.y - b.box[3] <= 110
                                   or set_into(b.box, s.frames)) \
                    and not any(b in (h.bylines if h else []) for h in (t.head for t in stories if t is not s)):
                signs.append(b)
        if head:
            a.headline = head.text
            block("headline", head.box, head.text, a)
            for d in head.decks:
                a.deck.append(text_of(d))
                block("deck", geo.union(l.box for l in d), a.deck[-1], a)
        for b in signs:
            a.byline = a.byline or b.text
            block("byline", b.box, b.text, a)
        for f in s.frames:
            block("body", f.box, text_of(f.lines), a)
        if s in out_of:
            a.continues_to, a.slug = out_of[s][0], out_of[s][1]
        if s in into:
            a.continued_from, a.slug = into[s][0], a.slug + " " + into[s][1]
        for kind, store in (("jump_out", out_of), ("jump_in", into)):
            if s in store:
                for b in blocks:
                    if b.type == kind and b.text == store[s][1] and b.article is None:
                        b.article = a
        articles.append(a)
    attributed = {b.text for b in blocks if b.type == "byline"}
    for b in bylines:
        if b.text not in attributed:
            block("byline", b.box, b.text)

    for b in digest:
        a = Article(page.num, section or "", b.headline, paragraphs=[(b.text, False)], digest=b.digest,
                    continues_to=jumps.label(b.target) if b.target else None)
        block("headline", b.head_box, b.headline, a)  # printed inside the item, boxed like any headline
        block("body", b.box, b.text, a)
        articles.append(a)

    pictured = {}
    headless = [h for h in headings if h not in [s.head for s in stories]]
    items = picture_items(headless, photos, captions, hr, prof)
    items += [item for item in lone_pictures([h for h in headless if h not in [p[0] for p in items]], photos, captions,
                                             stories, pointers, hr, colw, prof) if item[1] not in [p[1] for p in items]]
    for head, i, target in items:
        a = Article(page.num, section or "", head.text, continues_to=target)
        block("headline", head.box, head.text, a)
        articles.append(a)
        pictured[i] = (a, head)

    told = {l for s in stories for f in s.frames for l in f.lines} | {l for ls in captions.values() for l in ls}
    for i, photo in enumerate(photos):
        cap = sorted(captions.get(i, []), key=lambda l: (l.y, l.x))
        caption, credit = text_of(cap), text_of(sorted(credits.get(i, []), key=lambda l: (l.y, l.x)))
        cap_box = geo.union(l.box for l in cap) if cap else None
        k = None
        if stories and i not in pictured:
            allowed = enclosed(photo, page, lines, stories, told)
            k = choose_story(photo, cap_box, caption, stories, texts, hr, vr, allowed)
        a = pictured[i][0] if i in pictured else articles[k] if k is not None else None
        block("photo", photo, "", a)
        if a is None:
            continue
        above = [n for l, n in placed[k] if geo.x_overlap(l.box, photo) > 0.3 * l.w and l.y < photo[1]] if k is not None else []
        a.images.append(dict(box=photo, caption=caption, credit=credit, page=page.num,
                             after_paragraph=min(len(a.paragraphs), max(above) + 1) if above else 0))
        for b in blocks:
            if b.type in ("caption", "credit") and b.article is None and b.text in (caption, credit):
                b.article = a

    # whatever is left is shown too, so that nothing disappears without trace
    shown = {l for s in stories for f in s.frames for l in f.lines}
    heading_lines = {l for s in stories if s.head for l in s.head.lines + [x for d in s.head.decks for x in d]}
    spare = [l for l in lines + body if l not in shown and l not in heading_lines]
    unused = [h for h in headings if h not in [s.head for s in stories] + [h for _, h in pictured.values()]]
    for h in unused:
        block("headline", h.box, h.text)
    spare = [l for l in dict.fromkeys(spare) if not any(l in h.lines for h in unused + [h for _, h in pictured.values()])]
    for b in stack(spare, 0.9, lambda x, y: x.fam == y.fam and abs(x.size - y.size) <= 1):
        block("other", geo.union(l.box for l in b), text_of(b))
    drop_teasers(articles, blocks, prof)
    for a in articles:
        a.blocks = [b for b in blocks if b.article is a]
    small = [r for r in page.runs if r.size <= 14 and any(geo.centre_in((r.x, r.y, r.x2, r.y2), t, 4) for t in tables)]
    return PageResult(page.num, fol, section, page.width, page.height, blocks, articles, small, fol)


def drop_teasers(articles, blocks, prof):
    """A teaser box only advertises a page inside: its words are shown with the rest of the page, not as a story."""
    for a in [a for a in articles if len(a.text) < 250 and re.search(prof["teaser"], a.text)]:
        for b in [b for b in blocks if b.article is a]:
            b.article = None
            if b.type != "photo":
                b.type = "other"
        articles.remove(a)


def prof_pull(line, prof):
    # callouts are never set at headline display size: a profile naming such a face must not lose headlines
    return line.size < 2 * prof["head_min"] and bool(re.search(prof["pullquote"], line.fam))


def name_sections(results):
    """Sections carry on until a page names another, but never from one lettered part of the paper into the next."""
    def letter(num):
        m = jumps.PART.fullmatch(results[num].folio or "")
        return (m[1] or m[3]) if m else ""

    parts_ = collections.Counter(map(letter, results))
    section, part = "FRONT PAGE", None
    for num in sorted(results):
        r = results[num]
        mine = letter(num)
        if parts_[mine] < 3 or not mine:  # a label read once or twice is more likely a misreading
            mine = part
        if num > 1:
            section = r.section or (f"SECTION {mine}" if part and mine != part else section)
        part = mine
        r.section = section


def parse(pdf, prof, pages=None, tier="none", scorer=None, trace=None):
    """-> Issue. pages: page numbers, default all. prof: a loaded profile or a name. trace: a dump.Trace to record
    the intermediate stages in."""
    started = time.monotonic()
    if isinstance(prof, str):
        prof = profile.load(prof)
    doc = extract.Document(pdf, pages)
    loaded = doc.load()
    if trace:
        trace.extract(loaded)
    house = media.house_families(loaded, prof)
    widths = [w for p in loaded if (w := column_width(p.runs, prof))]
    colw = statistics.median(widths) if widths else 190.0
    second = second_faces(loaded, prof, house, colw)
    prof = with_second_faces(prof, second)
    heads = running_faces(loaded, prof)
    siblings = [f for f in sibling_heads(loaded, prof) if f not in heads]
    prof = with_faces(prof, siblings, "head")
    banners = banner_faces(loaded, prof, house)
    if trace:
        trace.issue(colw, house, second, siblings, heads, banners)
    own = scorer is None
    scorer = scorer or model.Scorer(tier)
    before = scorer.calls
    results = {}
    try:
        for p in loaded:
            results[p.num] = parse_page(p, prof, house, colw, scorer, banners, heads, trace)
            if trace:
                trace.page(results[p.num])
    finally:
        if own:
            scorer.close()
    # sections carry on until a page names another
    jumps.settle(results)
    name_sections(results)
    for r in results.values():
        for a in r.articles:
            a.section = r.section
    articles = jumps.stitch(jumps.spreads([a for n in sorted(results) for a in results[n].articles]), results)
    for i, a in enumerate(articles, 1):
        a.id = f"a{i}"
        for b in a.blocks:
            b.article = a
    return Issue(doc.pdf, prof["name"], results, articles, time.monotonic() - started, scorer.tier, scorer.calls - before)


def to_json(issue):
    """The output format of TRUTH_FORMAT.md: boxes in PDF points."""
    def points(box):
        return [round(v / extract.K, 1) for v in box]

    return dict(
        pages=[dict(page=n, printed=r.printed,
                    blocks=[dict(type=b.type, box=points(b.box), text=b.text,
                                 article=b.article.id if b.article else None) for b in r.blocks])
               for n, r in sorted(issue.pages.items())],
        articles=[dict(id=a.id, section=a.section, headline=a.headline, deck=a.deck, byline=a.byline,
                       paragraphs=[p for p, _ in a.paragraphs],
                       images=[dict(box=points(i["box"]), caption=i["caption"], credit=i["credit"],
                                    after_paragraph=i["after_paragraph"]) for i in a.images],
                       continues_to=a.continues_to, continued_from=a.continued_from,
                       joined=a.joined, tail_continues=a.tail_continues,
                       linked_article=a.link.id if a.link else None) for a in issue.articles],
        stats=dict(model=issue.model, model_calls=issue.model_calls))
