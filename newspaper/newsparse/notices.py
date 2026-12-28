"""Pages of notices (deaths, tributes): columns of justified small text in a face the paper does not use for its
stories, each notice opened by a name in larger or bold type. Layout tells them from advertisements."""
import collections
import dataclasses
import re

from . import geometry as geo


@dataclasses.dataclass(eq=False)
class Notice:
    name: object  # the line that opens it
    columns: list  # [[lines]], the text under the name, one list per column it runs through


def columns(lines, prof, colw):
    """Left edges and widths of the long stacks of justified text: [(x, width)], left to right."""
    at = collections.defaultdict(list)
    for l in lines:
        if l.size <= prof["body_sizes"][1] and l.w >= 0.95 * colw:
            at[round(l.x / 8)].append(l)
    out = []
    for stacked in at.values():
        width = max((l.w for l in stacked), key=lambda w: sum(abs(o.w - w) <= 3 for o in stacked))
        if sum(abs(l.w - width) <= 3 for l in stacked) >= 15 and width <= 1.6 * colw:
            out.append((min(l.x for l in stacked), width))
    return sorted(out)


def find(lines, prof, colw, hrules):
    """-> ([Notice], family) for a page set as notices, else ([], None)."""
    lo, hi = prof["body_sizes"]
    faces = collections.Counter(l.fam for l in lines if l.size <= hi and l.w >= 0.95 * colw)
    if not faces:
        return [], None
    fam = faces.most_common(1)[0][0]
    mine = [l for l in lines if l.fam == fam]
    cols = columns(mine, prof, colw)
    if (len(cols) < 2 or re.search(prof["body"], fam) or prof.face("caption_faces", fam, hi)
            or any(l.fam == fam and l.size >= prof["head_min"] for l in lines)):
        return [], None
    usual = collections.Counter(l.size for l in mine if l.size <= hi).most_common(1)[0][0]
    placed = []
    for x, width in cols:
        placed.append(sorted((l for l in mine if x - 4 <= l.x and l.x2 <= x + width + 8 and l.size <= prof["head_min"]),
                             key=lambda l: (l.y, l.x)))

    def is_name(l, x, below):
        return (abs(l.x - x) <= 6 and l.size > usual and len(l.text) < 60 and not re.search(r"[a-z]{3}\.$", l.text)  # an initial may close a name
                and below is not None and -0.5 * l.h <= below.y - l.y2 <= 2 * l.h and below.size <= l.size)

    named = [[is_name(l, x, next((n for n in column[i + 1:] if n.y > l.y + 0.4 * l.h), None))
              for i, l in enumerate(column)] for (x, _), column in zip(cols, placed)]
    names = [l for column, flags in zip(placed, named) for l, flag in zip(column, flags) if flag]
    ruled = sum(any(-4 <= l.y - h[1] <= 3 * l.h and geo.x_overlap(h, l.box) > 0 for h in hrules) for l in names)
    # a column of job or sales listings opens its items with the same few towns: names differ
    if len(names) < 3 or 2 * ruled < len(names) or len({l.text for l in names}) < 0.8 * len(names):
        return [], None
    out = []
    for column, flags in zip(placed, named):
        current = None
        for l, flag in zip(column, flags):
            if flag:
                out.append(Notice(l, [[]]))
                current = out[-1].columns[0]
            elif current is None:  # the text at the head of a column runs on from the notice before
                if not out:
                    continue
                out[-1].columns.append([l])
                current = out[-1].columns[-1]
            else:
                current.append(l)
    return [n for n in out if any(n.columns)], fam
