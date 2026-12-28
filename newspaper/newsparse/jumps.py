"""Page labels, "continued on / from" pointers, and joining the two parts of a story."""
import collections
import re

from .lines import join

STOP = re.compile(r"[.!?:”\"’')\]■◆●…]$")
MONTHS = r"(?:jan|feb|mar|apr|may|june?|july?|aug|sep|oct|nov|dec)[a-z]*\.?"


def label(value):
    """A page label as printed, comparable: 'Page A4' -> 'A4', 'following page' -> 'next'."""
    v = re.sub(r"(?i)\bpages?\b|[\s.]", "", value or "")
    if not v or re.search(r"(?i)follow|next", v):
        return "next"
    if re.search(r"(?i)preced|previous", v):
        return "prev"
    v = re.sub(r"(?i)^p(?=\d)", "", v)  # "P4" means page 4
    return "A1" if v.lower() == "one" else v.upper()


DATES = rf"(?i)\b{MONTHS}\s*\d{{1,2}}\b|\b\d{{1,2}}\s+{MONTHS}|\b(19|20)\d\d\b|[$₹]\s?\d+[.\d]*"


def sectioned(head_lines):
    """"4 ... | Section A | ...": the letter is named beside a bare page number."""
    for line in head_lines:
        named = re.search(r"\b(?i:section)\s+([A-Z]{1,2})\b", line.text)
        if not named:
            continue
        rest = re.sub(DATES, " ", line.text).strip()
        number = re.match(r"(\d{1,3})\b", rest) or re.search(r"\b(\d{1,3})$", rest)
        if number:
            return named[1] + number[1]
    return None


def folio(head_lines, width, prof):
    """(page label or None, section name or None) from the running head."""
    text = " ".join(l.text for l in head_lines)
    # "from Page A1" under the running head names another page, not this one
    head_lines = [l for l in head_lines if not find(l, prof)]
    clean = re.sub(DATES, " ", " ".join(l.text for l in head_lines))
    found = sectioned(head_lines)
    m = re.search(r"\b(\d{1,2}[A-Z]{1,2}|[A-HJ-Z]\s?\d{1,2})\b", clean)
    if found:
        pass
    elif m:
        found = m.group(1).replace(" ", "")
    else:
        for line in head_lines:
            alone = re.fullmatch(r"\W*(\d{1,3})\W*", line.text) or (
                (line.x < 0.15 * width or line.x2 > 0.85 * width)
                and re.search(r"^(\d{1,3})\b|\b(\d{1,3})$", re.sub(rf"(?i){MONTHS}\s*\d{{1,2}}|(19|20)\d\d", "", line.text).strip()))
            if alone:
                found = next(g for g in alone.groups() if g)
                break
    if found and found.isdigit():
        found = found.lstrip("0") or None  # "03" is the page that pointers call 3
    section = re.search(prof["sections"], text, re.I)
    codes = prof["section_codes"]  # some sections print only a code at the top of the page
    code = codes and re.search(r"\b(" + "|".join(map(re.escape, codes)) + r")\b", text)
    name = codes[code.group(1)] if code else (section.group(0).strip(" |•·").upper() if section else None)
    return found, name


PART = re.compile(r"([A-Z]{0,2})(\d{1,3})([A-Z]{0,2})")


def settle(pages):
    """Give every page a label before pointers are followed: the one printed on it, else counted on from a
    neighbour, else its number in the file. pages: {number: anything with a .folio, empty where none was read}"""
    read = {n for n, p in pages.items() if p.folio}
    # a section's front prints no label (or a bare digit from an index is taken for one): the page behind it tells
    for n in sorted(pages, reverse=True):
        behind = PART.fullmatch(pages[n + 1].folio or "") if n + 1 in read else None
        if not behind or not (behind[1] or behind[3]) or int(behind[2]) < 2:
            continue
        if n not in read or (pages[n].folio or "").isdigit():
            pages[n].folio = f"{behind[1]}{int(behind[2]) - 1}{behind[3]}"
            read.add(n)
    lettered = any(re.match(r"A\d", pages[n].folio or "") for n in read)
    # Unlettered papers print no number on the front, and advertisement pages may be wrapped round it: the front is
    # the first page with stories, and what comes before it has no number a pointer could name
    front = None
    if not lettered and read and all((pages[n].folio or "").isdigit() for n in read):
        first = min(read)
        front = next((n for n in sorted(pages) if n < first and getattr(pages[n], "articles", None)), None)
        if front and int(pages[first].folio) < 2:
            front = None
    previous = None
    for n in sorted(pages):
        page = pages[n]
        if not page.folio and front and n <= front:
            page.folio = "1" if n == front else ""
        elif not page.folio and n == 1:
            page.folio = "A1" if lettered else "1"
        elif not page.folio:
            m = PART.fullmatch(previous[1]) if previous and previous[1] else None
            page.folio = f"{m[1]}{int(m[2]) + n - previous[0]}{m[3]}" if m else str(n)
        previous = (n, page.folio)


def find(line, prof):
    """-> (kind, label, remaining text) when the line carries a continuation pointer."""
    for kind, key in (("in", "jump_in"), ("out", "jump_out")):
        m = re.search(prof[key], line.text)
        if not m:
            continue
        target = label(next((g for g in m.groups() if g), ""))
        rest = (line.text[:m.start()] + " " + line.text[m.end():]).strip()
        lead = re.match(r"(?i)\W*(see|continued|please|turn|from|→|»)\b|\W*[→»]", line.text)
        if len(line.text) <= 60 and (lead or len(rest) <= 30):
            rest = ""  # the whole line is the pointer, its slug included
        return kind, target, rest
    return None


# words of pointer lines and everyday words: none of them says which story a continuation belongs to
GENERIC = frozenset("""continued continues from page turn please see the and for with that this have has had was were
are will would could their there they them its his her she you your our who what when where why how not but can been
being into over under after before about also more than then some such only other said says new one two""".split())


def stems(text, least=4):
    """Words cut to five letters, so that "election" meets "elections" and "electoral"."""
    return {w[:5] for w in re.findall(rf"[a-z]{{{least},}}", (text or "").lower()) if w not in GENERIC}


class Evidence:
    """What two pieces of an issue's text say about belonging together. Only words few stories use can tell."""

    def __init__(self, articles):
        self.body = {id(a): stems(" ".join([a.headline] + [p for p, _ in a.paragraphs])) for a in articles}
        self.head = {id(a): stems(" ".join([a.headline, a.slug, a.label] + a.deck), 3) for a in articles}
        used = collections.Counter(w for s in self.body.values() for w in s)
        self.common = {w for w, n in used.items() if n > max(2, 0.08 * len(articles))}

    def weigh(self, a, t):
        """-> (weight, is there any evidence at all, do the title words name it). a: the story, t: the later part."""
        named = (self.head[id(a)] & self.head[id(t)]) - self.common
        called = (self.head[id(t)] & self.body[id(a)]) - self.common - named  # a keyword found in the story's text
        opening = stems(" ".join(p for p, _ in t.paragraphs[:8]) + " " + t.headline)
        shared = (self.body[id(a)] & opening) - self.common
        weight = 5 * len(named) + 2 * min(3, len(called)) + min(10, len(shared))
        return weight, bool(named or called or len(shared) >= 2), bool(named or called)

    def overlap(self, a, t):
        """Names in common, the issue's everyday ones too: two or more still choose between the stories of one page."""
        return len(names(a) & names(t))


def names(article):
    """Capitalised words that do not open a sentence, days and months apart: people, places, firms."""
    text = " ".join(p for p, _ in article.paragraphs[:8])
    found = {w[:5].lower() for w in re.findall(r"(?<![.!?:]\s)(?<=\s)[A-Z][a-z]{3,}", " " + text)}
    return found - GENERIC - CALENDAR


CALENDAR = frozenset("janua febru march april june july augus septe octob novem decem monda tuesd wedne thurs frida "
                     "satur sunda".split())


def open_end(a):
    return bool(a.paragraphs) and not STOP.search(a.paragraphs[-1][0])


def page_of(pages, want, after):
    """The page number a label refers to, looking forward (continued on) or back (continued from)."""
    if want == "next":
        return after + 1
    if want == "prev":
        return after - 1
    matches = [n for n, p in pages.items() if p.folio == want]
    ahead = [n for n in matches if n > after]
    return min(ahead) if ahead else max(matches, default=None)


def spreads(articles):
    """A story laid across two facing pages goes on with no pointer: the right-hand page has its later columns with no
    headline. Join them only where the sentence itself runs over, and only one story and one part can be meant."""
    taken = []
    for left in sorted({a.page for a in articles if a.page % 2 == 0}):
        parts = [t for t in articles if t.page == left + 1 and not t.headline and not t.label and not t.continued_from
                 and t.paragraphs and t.paragraphs[0][0][:1].islower() and len(t.text) >= 600]
        if len(parts) != 1:
            continue
        t = parts[0]
        stories = [a for a in articles if a.page == left and a.headline and not a.digest and not a.continues_to
                   and open_end(a) and len(a.text) >= 1000 and a.face == t.face and a.section == t.section]
        if len(stories) == 1:
            append(stories[0], t)
            taken.append(t)
    return [a for a in articles if a not in taken]


def followed(articles):
    """(page pointers a reader can follow, all page pointers) over a whole issue: the parts were joined, or the
    book links to a story on the page named. A link can lead to the wrong story; this cannot tell."""
    good = total = 0
    for a in articles:
        if a.joined:
            good, total = good + 1, total + 1 + bool(a.tail_continues)
            continue
        wants = [w for w in (a.continues_to, a.continued_from) if w]
        good, total = good + (bool(wants) and a.link is not None), total + len(wants)
    return good, total


def pairs(sources, tails, pages, weigh):
    """Every (score, source, later part) that could be a jump, given the pages the two name."""
    target = {id(a): page_of(pages, a.continues_to, a.page) for a in sources}
    wanted = collections.Counter(target.values())
    offered = collections.Counter(t.page for t in tails if t.continued_from)
    out = []
    for i, a in enumerate(sources):
        for j, t in enumerate(tails):
            if t is a or t.page <= a.page:
                continue
            on_target = t.page == target[id(a)]
            points_back = bool(t.continued_from) and page_of(pages, t.continued_from, t.page) == a.page
            if not (on_target or points_back):
                continue
            weight, shown, named = weigh(a, t)
            # without words in common, only the one story pointing to a page and the one part there pointing back
            sole = on_target and points_back and wanted[t.page] == 1 and offered[t.page] == 1
            # a part that names no page back is known only by the words of its title
            if not (shown or sole) or not t.continued_from and not named:
                continue
            score = weight + 3 * points_back + 4 * on_target + 2 * open_end(a)
            out.append((-score, i, j, a, t))
    return [(a, t) for *_, a, t in sorted(out, key=lambda o: o[:3])]


def append(a, t):
    """The later part t becomes the end of the story a."""
    offset = len(a.paragraphs)
    rest = list(t.paragraphs)
    if rest and a.paragraphs and open_end(a):
        a.paragraphs[-1] = (join(a.paragraphs[-1][0], rest.pop(0)[0]), a.paragraphs[-1][1])
        offset -= 1
    a.paragraphs += rest
    a.images += [dict(i, after_paragraph=max(0, offset + i["after_paragraph"])) for i in t.images]
    a.blocks += t.blocks
    a.byline = a.byline or t.byline
    a.continued_from = a.continued_from or t.continued_from
    a.joined = True
    a.tail_continues = t.continues_to


def stitch(articles, pages):
    """Join "continued from" parts onto the stories that point to them, best evidence first and through every hop;
    link what cannot be joined, where the words say to which story."""
    evidence = Evidence(articles)
    weigh = evidence.weigh
    sources = [a for a in articles if a.continues_to and not a.digest]  # a digest item points at a story
    # a part is known by its "continued from" line, or by a small title of its own on a page a story points to
    tails = [t for t in articles if t.continued_from or t.label and t.paragraphs]
    after, before = {}, {}
    for a, t in pairs(sources, tails, pages, weigh):
        if id(a) not in after and id(t) not in before:
            after[id(a)], before[id(t)] = t, a
    # parts that say where they come from, when the story's own pointer was not read
    for t in tails:
        if id(t) in before or not t.continued_from:
            continue
        source = page_of(pages, t.continued_from, t.page)
        best = None
        for a in articles:
            if a.page != source or a is t or a.digest or id(a) in after or a.continues_to or not open_end(a) \
                    or a.page >= t.page:
                continue
            weight, _, named = weigh(a, t)
            if named and (best is None or weight > best[0]):
                best = (weight, a)
        if best:
            after[id(best[1])], before[id(t)] = t, best[1]
    owner = {}
    for a in articles:
        if id(a) in before:
            continue
        owner[id(a)] = a
        part = after.get(id(a))
        while part is not None:
            append(a, part)
            owner[id(part)] = a
            part = after.get(id(part))
    kept = [a for a in articles if id(a) not in before]
    # pointers that could not be joined become links to the likeliest story on the page they name
    for a in kept:
        for want in ([] if a.joined else [a.continues_to, a.continued_from]):
            if not want:
                continue
            target = page_of(pages, want, a.page)
            best = None
            for t in articles:
                # a part already joined to its story is spoken for: nothing else points forward to it
                if t.page != target or t.digest or owner.get(id(t)) is a or want == a.continues_to and id(t) in before:
                    continue
                weight, shown, _ = weigh(t, a) if want == a.continued_from else weigh(a, t)
                # a digest item is a sentence or two: one word in common can be chance
                shown = shown and not (a.digest and weight < 2)
                common = evidence.overlap(a, t)
                rank = (weight if shown else 0, common)
                # an item of a digest names few people or places: one in common will do
                if (shown or common >= (1 if a.digest else 2)) and (best is None or rank > best[0]):
                    best = (rank, owner[id(t)])
            if best:
                a.link = best[1]
                break
    return kept
