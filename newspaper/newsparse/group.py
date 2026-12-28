"""Group a page's body lines into stories from layout evidence alone: column alignment, ruled lines and
boxes, headlines, the PDF's drawing order and text objects, and how the text runs on from column to column."""
import collections
import dataclasses
import re
import statistics

from . import geometry as geo

STOP = re.compile(r"[.!?:”\"’')\]■◆●…]$")


def rules(shapes, exclude=()):
    """(horizontal, vertical) ruled lines from drawn shapes; boxed panels contribute their edges."""
    h, v = [], []
    for x1, y1, x2, y2, paint in shapes:
        w, t = x2 - x1, y2 - y1
        if t <= 6 and w >= 8:
            h.append([x1, y1, x2, y2])
        elif w <= 5 and t >= 8:
            v.append([x1, y1, x2, y2])
        elif w > 100 and t > 60 and paint == "stroke":
            h += [[x1, y1, x2, y1], [x1, y2, x2, y2]]
            v += [[x1, y1, x1, y2], [x2, y1, x2, y2]]

    def merged(lines, a, b):  # dotted and dashed rules are many short strokes: a = axis along, b = across
        out = []
        for s in sorted(lines, key=lambda s: (round(s[b] / 3), s[a])):
            p = out[-1] if out else None
            # strokes of one rule touch or nearly: two rules at one height in different columns do not
            if p and abs(p[b] - s[b]) <= 2 and s[a] - p[a + 2] <= 7 and p[a] - s[a + 2] <= 7:
                p[a], p[a + 2] = min(p[a], s[a]), max(p[a + 2], s[a + 2])
            else:
                out.append(list(s))
        return out

    h = [s for s in merged(h, 0, 1) if s[2] - s[0] >= 40]
    v = [s for s in merged(v, 1, 0) if s[3] - s[1] >= 35]
    # a rule along the border of a picture or an advertisement is part of it
    keep = lambda s: not any(geo.centre_in(s, e, 3) for e in exclude)
    return [tuple(s) for s in h if keep(s)], [tuple(s) for s in v if keep(s)]


@dataclasses.dataclass(eq=False)
class Heading:
    lines: list
    box: tuple
    text: str
    size: int
    decks: list = dataclasses.field(default_factory=list)    # [[lines]]
    bylines: list = dataclasses.field(default_factory=list)  # [Byline]
    end: float = 0.0     # bottom of headline, deck and byline: rules above this are inside the story
    opens: bool = False  # a jump head: text flows down the columns, and on under it from the next column's top


@dataclasses.dataclass(eq=False)
class Byline:
    lines: list
    box: tuple
    text: str


class Frame:
    """Consecutive lines straight down one column."""

    def __init__(self, line):
        self.lines = [line]
        self.head = None

    def add(self, line):
        self.lines.append(line)

    def settle(self):
        ls = self.lines
        x = statistics.median_low([l.x for l in ls])
        self.x = min((l.x for l in ls if abs(l.x - x) <= 9), default=x)  # the column edge, ignoring indents
        self.x2 = max(l.x2 for l in ls)
        self.y, self.y2 = min(l.y for l in ls), max(l.y2 for l in ls)
        self.order = min(l.order for l in ls)
        self.obj = collections.Counter(l.obj for l in ls).most_common(1)[0][0]

    @property
    def cx(self):
        return (self.x + self.x2) / 2

    @property
    def box(self):
        return self.x, self.y, self.x2, self.y2


@dataclasses.dataclass(eq=False)
class Story:
    head: Heading
    frames: list
    bylines: list = dataclasses.field(default_factory=list)


def make_frames(body, colw, hrules, breaks):
    """breaks: boxes (headlines, bylines) no column runs through."""
    frames = []

    def ruled(x, y1, y2):
        return any(h[0] - 4 <= x <= h[2] + 4 and y1 < h[1] < y2 for h in hrules)

    for line in sorted(body, key=lambda l: (l.y, l.x)):
        best = None
        for f in frames:
            last = f.lines[-1]
            dy = line.y - last.y
            if not 0.35 * last.h < dy <= 2.6 * max(last.h, line.h) or abs(line.size - last.size) > 1.5:
                continue
            left = min(l.x for l in f.lines[-4:])
            right = max(l.x2 for l in f.lines[-4:])
            aligned = abs(line.x - left) <= 0.2 * colw
            inside = -0.2 * colw <= line.x - left <= 0.7 * colw and line.x2 <= max(right, left + colw) + 8
            back = 0 < left - line.x <= 0.7 * colw and last.x2 <= line.x + colw + 8  # after lines set around something
            if not (aligned or inside or back) or geo.x_overlap(line.box, last.box) <= 0:
                continue
            mid = (line.cx + last.cx) / 2
            if ruled(mid, last.y + last.h * 0.6, line.y + line.h * 0.4):
                continue
            if any(b[0] - 6 <= line.cx <= b[2] + 6 and last.y + last.h * 0.5 < (b[1] + b[3]) / 2 < line.y for b in breaks):
                continue
            score = (dy, abs(line.x - left))
            if best is None or score < best[0]:
                best = (score, f)
        if best:
            best[1].add(line)
        else:
            frames.append(Frame(line))
    for f in frames:
        f.settle()
    return frames


def centred_rows(headings, frames, colw, hrules):
    """A headline set in the middle of several columns is narrower than its story: the columns that start level with
    the ones under it, evenly to both sides, are its own, though the headline above spans them too."""
    for i, m in enumerate(headings):
        if m.box[2] - m.box[0] < 1.8 * colw:
            continue
        under = [f for f in frames if f.head == i and -4 <= f.y - m.box[3] <= 130]
        if not under:
            continue
        top = min(f.y for f in under)
        level = sorted((f for f in frames if abs(f.y - top) <= 8
                        and (f.head in (None, i) or headings[f.head].box[3] < m.box[1])), key=lambda f: f.x)
        rows = [[]]
        for f in level:  # neighbouring columns only
            if rows[-1] and f.x - rows[-1][-1].x > 1.4 * colw:
                rows.append([])
            rows[-1].append(f)
        for row in rows:
            if not any(f.head == i for f in row):
                continue
            left, right = row[0].x, max(f.x2 for f in row)
            even = abs(left + right - m.box[0] - m.box[2]) <= 0.6 * colw
            other = any(k is not m and m.box[1] < k.box[1] < top and min(k.box[2], right) > max(k.box[0], left)
                        for k in headings)
            if even and not other:
                for f in row:
                    if not any(h[0] - 4 <= f.cx <= h[2] + 4 and m.box[3] < h[1] < f.y - 2 for h in hrules):
                        f.head = i


def group(headings, body, colw, hrules, vrules):
    """-> [Story], each with its columns in reading order"""
    breaks = [h.box for h in headings] + [b.box for h in headings for b in h.bylines]
    frames = make_frames(body, colw, hrules, breaks)
    frames.sort(key=lambda f: f.order)

    def separates(x, top, y):
        """Is there a rule, at x between a headline's end (top) and y, that divides stories?"""
        for h in hrules:
            if not (h[0] - 4 <= x <= h[2] + 4 and top + 2 < h[1] < y - 2):
                continue
            if h[2] - h[0] > 1.35 * colw:
                return True
            # a short rule with no story text above it only sets the headline off from its story
            if any(top - 4 <= f.y < h[1] and f.x - 6 <= x <= f.x2 + 6 for f in frames):
                return True
        return False

    def head_between(x, y1, y2):
        return any(m.box[0] - 8 <= x <= m.box[2] + 8 and y1 - 2 <= m.box[1] and m.box[3] <= y2 + 6 for m in headings)

    # which headlines each text object draws
    titled = collections.defaultdict(set)
    for i, m in enumerate(headings):
        for l in m.lines:
            if l.obj:
                titled[l.obj].add(i)

    # 1. the headline a column sits under, if nothing printed comes between them
    for f in frames:
        under = [i for i, m in enumerate(headings)
                 if (m.box[0] - 8 <= f.cx <= m.box[2] + 8 or geo.x_overlap(m.box, f.box) > 0.35 * colw)
                 and m.box[1] < f.y and m.box[3] <= f.y + 6 and not separates(f.cx, m.end, f.y + 4)]
        if under:
            f.head = max(under, key=lambda i: headings[i].box[3])
    for f in frames:  # a text object that draws exactly one headline names its columns
        if f.head is None and len(titled.get(f.obj, ())) == 1:
            i = next(iter(titled[f.obj]))
            m = headings[i]
            # a jump head names what follows it: its own column below, and columns further right
            before = m.opens and (f.x < m.box[0] - 0.5 * colw or f.x < m.box[0] + 0.5 * colw and f.y < m.box[1])
            if not before and not separates(f.cx, m.end, f.y):
                f.head = i

    centred_rows(headings, frames, colw, hrules)

    # 2. join columns into stories, strongest evidence first
    parent = list(range(len(frames)))
    heads = [{f.head} - {None} for f in frames]

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    def link(a, b):
        a, b = find(a), find(b)
        if a != b and len(heads[a] | heads[b]) <= 1:  # never two headlines in one story
            parent[b] = a
            heads[a] |= heads[b]

    stacked, beside = [], []
    for i, a in enumerate(frames):
        for j, b in enumerate(frames):
            if i == j:
                continue
            drawn = abs(a.order - b.order) <= len(a.lines) + 2 and a.obj == b.obj and a.obj is not None
            if abs(a.x - b.x) <= colw * 0.3 and b.y >= a.y2 - 4 and b.y > a.y:  # b below a in one column
                clear = not any(h[0] - 4 <= a.cx <= h[2] + 4 and a.y2 - 4 < h[1] < b.y + 4 for h in hrules)
                nearest = not any(c is not a and c is not b and abs(c.x - a.x) <= colw * 0.3 and a.y2 - 4 <= c.y < b.y
                                  for c in frames)
                if clear and nearest and not head_between(a.cx, a.y2 - 4, b.y + 4):
                    stacked.append((b.y - a.y2, i, j))
            elif colw * 0.6 < b.x - a.x < colw * 1.8:  # b in the next column to the right
                if any(m.opens and m.box[0] - 8 <= a.cx <= m.box[0] + colw and m.box[1] >= a.y2 - 4 for m in headings):
                    continue  # another part opens below a: that one, not a, runs on to the next column
                if any(m.opens and abs(m.box[0] - b.x) <= 0.3 * colw and -4 <= b.y - m.box[3] <= 4 * b.lines[0].h
                       for m in headings):
                    continue  # b begins a part of its own
                top, bottom = max(a.y, b.y), min(a.y2, b.y2)  # where the two stand side by side
                if bottom - top < 40:
                    top, bottom = min(a.y, b.y), max(a.y2, b.y2)
                if any(a.x2 - 4 <= v[0] <= b.x + 4 and min(v[3], bottom) - max(v[1], top) > 40 for v in vrules):
                    continue
                lo, hi = sorted((a.y, b.y))
                if any(h[0] <= a.cx and h[2] >= b.cx and lo + 3 < h[1] < hi - 3 for h in hrules):
                    continue  # a rule across both columns puts them in different bands
                last, first = a.lines[-1], b.lines[0]
                open_end = not STOP.search(last.text)
                lower = first.text[:1].islower()
                runs_on = open_end and (lower or last.text.endswith("-"))
                indented = first.x - b.x >= 6
                flush = not indented and last.x2 >= a.x2 - 10  # no new paragraph at the break
                score = 3 * runs_on + 2 * drawn + flush - 2 * (not runs_on and indented and not drawn)
                if runs_on or drawn or (flush and open_end):
                    beside.append((-score, abs(a.y - b.y), i, j))
    # columns of one text object belong together when nothing says they sit under different headlines
    same = collections.defaultdict(list)
    for i, f in enumerate(frames):
        if f.obj is not None:
            same[f.obj].append(i)
    for members in same.values():
        named = {frames[i].head for i in members} - {None}
        for h in named or {None}:
            mine = [i for i in members if len(named) <= 1 or frames[i].head == h]
            for i in mine[1:]:
                a, b = frames[mine[0]], frames[i]
                lo, hi = sorted((a.y, b.y))
                if not any(r[0] <= min(a.cx, b.cx) and r[2] >= max(a.cx, b.cx) and lo + 3 < r[1] < hi - 3
                           and r[2] - r[0] > 1.35 * colw for r in hrules):
                    link(mine[0], i)
    for _, i, j in sorted(stacked):
        link(i, j)
    taken_from, taken_to = set(), set()  # one column runs on into one column
    for *_, i, j in sorted(beside):
        if i not in taken_from and j not in taken_to and find(i) != find(j):
            link(i, j)
            if find(i) == find(j):
                taken_from.add(i)
                taken_to.add(j)

    # 3. name each story
    stories = collections.defaultdict(list)
    for i, f in enumerate(frames):
        stories[find(i)].append(f)
    by_head, loose = collections.defaultdict(list), []
    for root, fs in stories.items():
        if heads[root]:
            by_head[next(iter(heads[root]))] += fs
        else:
            loose.append(fs)
    # a headline set beside its story, or one whose story starts in another column
    for fs in sorted(loose, key=lambda fs: min(f.x for f in fs)):
        x, y = min(f.x for f in fs), min(f.y for f in fs)
        near = [i for i, m in enumerate(headings) if not by_head.get(i) and m.box[0] < x
                and m.box[1] < y + 70 and y - m.end < 500 and x - m.box[2] < 1.2 * colw
                and not separates(x + colw / 2, m.end, y)]
        if near:
            by_head[max(near, key=lambda i: (headings[i].box[0], headings[i].box[1]))] += fs
        else:
            by_head[("loose", id(fs[0]))] += fs

    out = []
    for key, fs in by_head.items():
        out.append(Story(None if isinstance(key, tuple) else headings[key], reading_order(fs, colw)))
    out.sort(key=lambda s: (s.frames[0].y, s.frames[0].x))
    return out


def reading_order(frames, colw):
    """Columns left to right, each top to bottom."""
    column, edge, keyed = -1, None, []
    for f in sorted(frames, key=lambda f: f.x):
        if edge is None or f.x - edge > colw * 0.5:
            column, edge = column + 1, f.x
        keyed.append(((column, f.y), f))
    return [f for _, f in sorted(keyed, key=lambda k: k[0])]
