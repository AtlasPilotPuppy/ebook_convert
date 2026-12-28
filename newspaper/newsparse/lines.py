"""Text runs -> printed lines: words set in other faces (bold names, small capitals, italics) rejoin their
line, drop capitals rejoin their word, and a line never crosses a column gutter or a ruled line."""
import collections
import dataclasses
import re
import statistics


SMALL_CAPS = re.compile(r"SC(?![a-z])|SmallCaps")
SC_OPENING = re.compile(r"^(?:by [a-z][a-z .’'-]{3,60}$|[a-z][a-z .,'’()-]{2,40}—)")  # a byline or a dateline


@dataclasses.dataclass(eq=False)
class Line:
    x: float
    y: float
    x2: float
    y2: float
    fam: str            # the face carrying most of the letters
    size: int
    text: str
    order: int          # drawing order of its first run
    runs: list
    obj: tuple = None   # (text object, form)
    sub: bool = False   # a subheading inside a story

    @property
    def bold(self):
        return sum(len(r.text) for r in self.runs if r.bold) > 0.6 * sum(len(r.text) for r in self.runs)

    @property
    def box(self):
        return self.x, self.y, self.x2, self.y2

    @property
    def w(self):
        return self.x2 - self.x

    @property
    def h(self):
        return self.y2 - self.y

    @property
    def cx(self):
        return (self.x + self.x2) / 2


def body_size(fam, size, prof):
    """Is this a size the face sets stories in: the profile's, or one learnt for a second face of this issue?"""
    lo, hi = prof["body_sizes"]
    return lo <= size <= hi or (fam, size) in prof.get("second_sizes", ())


def body_match(run, prof):
    return body_size(run.fam, run.size, prof) and bool(re.search(prof["body"], run.fam))


def column_width(runs, prof):
    """Typical justified body line width on the page (units), or None."""
    widths = [r.w for r in runs if body_match(r, prof) and r.w > 110]
    if len(widths) < 12:
        return None
    # the densest width, so that wrapped and indented lines do not pull it down
    best = max(widths, key=lambda w: sum(abs(v - w) <= 6 for v in widths))
    return statistics.median(v for v in widths if abs(v - best) <= 6)


def column_edges(runs, prof, colw):
    starts = collections.Counter(round(r.x / 3) for r in runs if body_match(r, prof) and r.w > 0.6 * colw)
    return {k for k, n in starts.items() if n >= 4}


def build(runs, prof, colw, vrules=()):
    """-> [Line] top to bottom"""
    edges = column_edges(runs, prof, colw)
    drops = [r for r in runs if len(r.text.strip()) == 1 and r.text.strip().isalpha() and r.size >= 2.2 * prof["body_sizes"][0]
             and r.h >= 2 * prof["body_sizes"][1]]
    skip = set(map(id, drops))
    open_lines, done = collections.defaultdict(list), []

    lefts = [k * 3 for k in edges]

    def one_column(first, r):
        """Would r, joined to the line that begins with first, still be story text inside one column? Then a wide
        gap is only the spacing of a justified line."""
        return (body_match(first, prof) and body_match(r, prof)
                and any(-2 <= first.x - e <= 45 and r.x + r.w - e <= colw * 1.02 + 2 for e in lefts))

    def walled(a, b, y1, y2):
        return any(a - 1 <= v[0] <= b + 1 and min(v[3], y2) - max(v[1], y1) > 0.5 * (y2 - y1) for v in vrules)

    for r in sorted((r for r in runs if id(r) not in skip), key=lambda r: (r.x, r.y)):
        mid = r.y + r.h / 2
        best = None
        for bucket in range(int(mid // 20) - 2, int(mid // 20) + 3):
            for seg in open_lines[bucket]:
                last = seg[-1]
                gap = r.x - (last.x + last.w)
                size = min(r.size, last.size)
                big = max(r.size, last.size)
                if abs(mid - (last.y + last.h / 2)) > 0.4 * max(min(r.h, last.h), 8) or gap < -0.8 * big:
                    continue
                spread = gap > 0.35 * size and one_column(seg[0], r)
                if gap > 2.2 * size and not spread:
                    continue
                if gap > 2 and walled(last.x + last.w, r.x, r.y, r.y + r.h):
                    continue
                if gap > 0.35 * size and not spread:
                    wide = r.x + r.w - seg[0].x > colw * 1.06
                    if size <= prof["body_sizes"][1] + 1:
                        new_column = round(r.x / 3) in edges or round((r.x - 1.5) / 3) in edges
                        if new_column or wide or gap > 1.6 * size:
                            continue
                    elif gap > 0.7 * size or big > 1.25 * size:
                        continue
                if best is None or gap < best[0]:
                    best = (gap, seg)
        if best:
            best[1].append(r)
        else:
            open_lines[int(mid // 20)].append([r])
    for segs in open_lines.values():
        done.extend(segs)

    out = []
    for seg in done:
        chars = collections.Counter()
        for r in seg:
            chars[(r.fam, r.size)] += len(r.text.strip())
        (fam, size), _ = chars.most_common(1)[0]
        # a dateline in the body family's small capitals is set larger than the text it opens: the text decides
        if size > prof["body_sizes"][1] and re.search(prof["body"], fam):
            story = collections.Counter()
            for r in seg:
                if body_match(r, prof):
                    story[(r.fam, r.size)] += len(r.text.strip())
            if story:
                (fam, size), _ = story.most_common(1)[0]
        text = seg[0].text
        if SMALL_CAPS.search(seg[0].fam) and SC_OPENING.match(text):
            text = text.upper()  # small capitals are extracted as lower case
        for a, b in zip(seg, seg[1:]):
            gap = b.x - (a.x + a.w)
            spaced = text.endswith(" ") or b.text.startswith(" ") or gap > 0.14 * max(a.size, b.size)
            if a.glue:  # the run stops inside a word, after a ligature
                text = text.rstrip() + b.text.lstrip()
            else:
                text += (" " if spaced else "") + b.text
        out.append(Line(min(r.x for r in seg), min(r.y for r in seg), max(r.x + r.w for r in seg),
                        max(r.y + r.h for r in seg), fam, size, " ".join(text.split()),
                        min(r.order for r in seg), list(seg)))
    out.sort(key=lambda l: (l.y, l.x))

    for d in drops:  # the capital belongs to the first line beside it
        beside = [l for l in out if -2 <= l.x - (d.x + d.w) <= 2.5 * prof["body_sizes"][1] and -8 <= l.y - d.y <= d.h * 0.45]
        letter = d.text.strip()
        if beside:
            first = min(beside, key=lambda l: (l.y, l.x))
            first.x, first.text = d.x, letter + first.text
            first.runs.append(d)
        else:
            out.append(Line(d.x, d.y, d.x + d.w, d.y + d.h, d.fam, d.size, letter, d.order, [d]))
    out.sort(key=lambda l: (l.y, l.x))
    return out


def join(a, b):
    """Put two pieces of running text together, mending a hyphenated word."""
    if not a:
        return b
    if not b:
        return a
    if re.search(r"[^\W\d_]-$", a) and b[:1].islower():
        return a[:-1] + b
    if a.endswith(("—", "-", "–")) and not a.endswith(" –"):
        return a + b
    return a + " " + b


def text_of(lines):
    s = ""
    for line in lines:
        s = join(s, line.text)
    return s


def stack(lines, gap=0.9, same=None):
    """Lines that sit under one another -> blocks (lists), top to bottom."""
    blocks = []
    for line in sorted(lines, key=lambda l: (l.y, l.x)):
        for b in reversed(blocks):
            last = b[-1]
            left, right = min(l.x for l in b), max(l.x2 for l in b)
            across = min(right, line.x2) - max(left, line.x)
            if (across > 0.3 * min(line.w, right - left) and -0.7 * line.h <= line.y - last.y2 <= gap * line.h
                    and (same is None or same(last, line))):
                b.append(line)
                break
        else:
            blocks.append([line])
    return blocks
