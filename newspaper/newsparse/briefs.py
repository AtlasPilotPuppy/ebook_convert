"""Digest columns: short items that each open with a bullet and a bold lead-in and end with the page that has the
whole story. Each item is a piece of its own; none of them is a caption, and none runs on into the next."""
import dataclasses
import re

from . import geometry as geo
from .lines import join

# a symbol-font glyph (private use) or a printed bullet
BULLET = re.compile(r"^\s*[\ue000-\uf8ff■□▪◆◇●•▶►❖]+\s*")
LEADERS = re.compile(r"(\.\s?){4,}|…{2,}")  # an index line, "Name ........ B2", not an item


@dataclasses.dataclass(eq=False)
class Brief:
    lines: list
    box: tuple
    headline: str
    text: str
    target: str = None  # the page the item points to
    digest: str = ""    # the title over the column
    head_box: tuple = None  # where the words of the headline are printed


def lead_in(lines):
    """The bold words an item opens with."""
    out = ""
    for line in lines:
        bold, first = "", line is lines[0]
        for r in line.runs:
            text = BULLET.sub("", r.text) if first else r.text
            if not text.strip():
                continue
            if not r.bold:
                return join(out, " ".join(bold.split()))
            bold += r.text if not first else text
        out = join(out, " ".join(bold.split()))
    return out


def lead_box(lines, head):
    """The box round the words of an item's headline, which is printed as part of its text."""
    need = sum(c.isalnum() for c in head)
    boxes = []
    for r in (r for line in lines for r in line.runs):
        letters = sum(c.isalnum() for c in BULLET.sub("", r.text))
        if letters and need > 0:
            boxes.append((r.x, r.y, r.x + r.w, r.y + r.h))
            need -= letters
    return geo.union(boxes) if boxes else lines[0].box


def items(lines, colw):
    """Bullet-led runs of lines: the bullet line and the lines set tight under it in its column."""
    ordered = sorted(lines, key=lambda l: (l.y, l.x))
    out = []
    for first in ordered:
        if not BULLET.match(first.text) or first.w > 1.25 * colw:
            continue
        item = [first]
        for l in ordered:
            last = item[-1]
            if l.y <= last.y + 0.4 * last.h or l.y - last.y2 > 0.7 * last.h:
                continue
            if abs(l.x - first.x) > 0.25 * colw or abs(l.size - first.size) > 1 or l.w > 1.25 * colw:
                continue
            if BULLET.match(l.text):
                break
            item.append(l)
        out.append(item)
    return out


def find(lines, prof, colw):
    """-> ([Brief], the lines they use up, their column titles included)"""
    found = []
    for item in items(lines, colw):
        head = lead_in(item)
        text = ""
        for l in item:
            text = join(text, l.text)
        text = BULLET.sub("", text)
        if len(head.split()) < 5:  # a bold name or two is not a title: take a few words, to say what the item is about
            head = " ".join(text.split()[:max(5, len(head.split()))]).rstrip(",;:")
        if len(head) < 3 or LEADERS.search(text):
            continue
        ref = re.search(prof["brief_ref"], text)
        target = ref.group(1) if ref else None
        if ref:
            text = text[:ref.start()].rstrip()
        found.append(Brief(item, geo.union(l.box for l in item), head, text, target, head_box=lead_box(item, head)))
    # one bulleted line proves nothing, and a list inside a story points to no pages: ask for a column of pointers
    columns = []
    for b in sorted(found, key=lambda b: (b.box[0], b.box[1])):
        column = next((c for c in columns if abs(c[0].box[0] - b.box[0]) <= 0.15 * colw), None)
        columns.append([b]) if column is None else column.append(b)
    out, used = [], set()
    for column in columns:
        pointing = sum(b.target is not None for b in column)
        if pointing < 2 or pointing < 0.6 * len(column):
            continue
        box = geo.union(b.box for b in column)
        over = sorted((l for l in lines if l.size >= prof["head_min"] and re.search(prof["head"], l.fam)
                       and l.w <= 1.25 * colw and geo.x_overlap(l.box, box) > 0.5 * l.w and 0 <= box[1] - l.y2 <= 200),
                      key=lambda l: l.y)
        title = " ".join(l.text for l in over)
        used.update(over)
        for b in sorted(column, key=lambda b: b.box[1]):
            b.digest = title or "In brief"
            out.append(b)
            used.update(b.lines)
    return out, used
