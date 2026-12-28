"""What on a page is not story text: advertisements, photographs, captions, credits, tables and graphics."""
import collections
import re

from . import geometry as geo
from .briefs import LEADERS
from .group import STOP, rules
from .lines import Line, body_match, stack

CREDIT = re.compile(r"^(?:PHOTOS?\b.{0,80}|[A-Z][A-Z0-9 .,’'&-]+/\s?[A-Z][A-Z0-9 .,’'/&()-]*"
                    r"|.{0,60}\b(?:GETTY IMAGES|REUTERS|ASSOCIATED PRESS|AFP|PTI|ANI))$")


def stem(family):
    """'FranklinITCStd-Light' -> 'Franklin', 'NYTCheltenham' -> 'NYT': the type family a face belongs to."""
    m = re.match(r"[A-Z]+(?=[A-Z][a-z]|[-_0-9 ,]|$)|[A-Z]?[a-z]+", family)
    return m.group(0) if m else family


def house_families(pages, prof):
    """Type families the paper itself sets stories in, learnt from the faces the profile names."""
    out = set()
    for page in pages:
        for r in page.runs:
            if (body_match(r, prof) or (re.search(prof["head"], r.fam) and r.size >= prof["head_min"])
                    or prof.face("caption_faces", r.fam, r.size) or prof.face("byline_faces", r.fam, r.size)
                    or prof.face("credit_faces", r.fam, r.size)):
                out.add(stem(r.fam))
    return out


def merged_images(page):
    """A picture is often drawn in strips or tiles: join the pieces that touch."""
    boxes = [b for b in page.images if geo.area(b) > 60]
    out = [geo.union(boxes[i] for i in c) for c in geo.clusters(boxes, pad=1.5)]
    return [geo.intersection(b, page.crop) for b in out if geo.area(geo.intersection(b, page.crop)) > 100]


def chars(lines):
    return sum(len(l.text) for l in lines)


def captioned(box, lines, prof, house, page=None, images=()):
    """Is there the paper's own small type right under or beside this picture?"""
    vrules = rules(page.shapes)[1] if page else ()

    def elsewhere(l):
        """Type beside this picture that is another picture's caption, or lies beyond a ruled line."""
        return any(i != box and geo.x_overlap(l.box, i) > 0.5 * l.w and -6 <= l.y - i[3] <= 30 for i in images) \
            or any(min(l.x2, box[2]) - 2 <= v[0] <= max(l.x, box[0]) + 2 and geo.y_overlap(v, l.box) > 0 for v in vrules)

    for l in lines:
        if stem(l.fam) not in house or l.size > prof["body_sizes"][1] + 1:
            continue
        named = prof.face("caption_faces", l.fam, l.size) or prof.face("credit_faces", l.fam, l.size)
        under = geo.x_overlap(l.box, box) > 20 and -6 <= l.y - box[3] <= (45 if named else 28)
        beside = named and geo.y_overlap(l.box, box) > 5 and -5 <= max(l.x - box[2], box[0] - l.x2) <= 40
        if under or beside and not elsewhere(l):
            return True
    return False


PHONE = re.compile(r"(?<!\d)(?:\d{10}|\d{5}[ -]\d{5}|\(?\d{3}\)?[-. ]\d{3}[-. ]\d{4})(?!\d)")


def classified(lines, prof):
    """Is this a page of sold notices: telephone numbers everywhere and next to no story text?"""
    if sum(bool(PHONE.search(l.text)) for l in lines) < 12:
        return False
    story = sum(len(l.text) for l in lines if body_match(l.runs[0], prof))
    return story < 0.05 * chars(lines)


def columns_in(box, lines):
    """A block of small type cut at its gutters -> one box for each column."""
    inside = [l for l in lines if geo.centre_in(l.box, box)]
    if not inside:
        return [box]
    wide = sorted(l.w for l in inside)[9 * len(inside) // 10]
    runs = []
    for x1, x2 in sorted((l.x, l.x2) for l in inside if l.w <= 1.15 * wide):  # a heading over two columns is wider
        if runs and x1 < runs[-1][1] - 2:
            runs[-1][1] = max(runs[-1][1], x2)
        else:
            runs.append([x1, x2])
    out = [(x1, box[1], x2, box[3]) for x1, x2 in runs if x2 - x1 >= 0.5 * wide]
    return out or [box]


def classified_ads(page, lines, tables_, ads):
    """What a classified page holds besides the advertisements found on it: its listings, a column at a time, and
    its coloured panels."""
    out = [c for t in tables_ for c in columns_in(t, lines)]
    total = page.width * page.height
    for s in page.shapes:
        box = s[:4]
        if (box[2] - box[0] > 100 and box[3] - box[1] > 60 and geo.area(box) < 0.3 * total and box[1] > 0.12 * page.height
                and sum(geo.overlap(box, a) for a in ads + out) < 0.3 * geo.area(box)):
            out.append(box)
    return out


def is_credit_text(text):
    return len(text) < 90 and sum(c.isdigit() for c in text) < 3 and bool(CREDIT.match(text))


def side_line(box, text):
    """A sideways credit, so that it can be handled like any other."""
    return Line(box[0], box[1], box[2], box[3], "", 0, text, 0, [])


def editorial(box, lines, page, prof):
    """Signs that a picture belongs to the paper's own pages: a photo credit at its edge, level or sideways, or a
    headline set close over or under it with no ruled line between."""
    hrules = rules(page.shapes)[0]

    def ruled(top, bottom):
        return any(top + 2 < h[1] < bottom - 4 and geo.x_overlap(h, box) > 0.5 * (box[2] - box[0]) for h in hrules)

    for edge, text in page.vertical:
        if is_credit_text(text) and geo.y_overlap(edge, box) > 0 and min(abs(edge[2] - box[0]), abs(edge[0] - box[2]),
                                                                        abs(edge[0] - box[0]), abs(edge[2] - box[2])) <= 22:
            return True
    for l in lines:
        across = geo.x_overlap(l.box, box)
        if across <= 0.5 * l.w:
            continue
        credit = prof.face("credit_faces", l.fam, l.size) or (l.size < prof["body_sizes"][0] and is_credit_text(l.text))
        if credit and (-25 <= l.y - box[3] <= 45 or -5 <= box[1] - l.y2 <= 20):
            return True
        if l.size >= prof["head_min"] and re.search(prof["head"], l.fam) and len(l.text) > 3 \
                and (-5 <= l.y - box[3] <= 100 and not ruled(box[3], l.y)
                     or -5 <= box[1] - l.y2 <= 100 and not ruled(l.y2, box[1])):
            return True
    return False


def artwork(page, lines, images, prof, house):
    """Advertisements drawn whole, their lettering as outlines or pixels: printed boxes and pictures with no live
    text, in a band of the page that has none either, or boxes that are mostly picture or drawing."""
    total = page.width * page.height
    drawn = [s[:4] for s in page.shapes]
    frames = [b for b in drawn if b[2] - b[0] > 110 and b[3] - b[1] > 60 and 0.01 * total <= geo.area(b) < 0.85 * total]
    pictures = [i for i in images if 0.01 * total <= geo.area(i) < 0.85 * total]
    if not frames and not pictures:
        return []

    def silent(box, most=25):
        return chars([l for l in lines if geo.centre_in(l.box, box)]) <= most

    def spoken_for(box):
        return captioned(box, lines, prof, house, page, images) or editorial(box, lines, page, prof) \
            or page.num == 1 and box[3] < 0.2 * page.height

    # the bands between the rules that cross the page: a silent one under (or over) a page of stories is sold space
    cuts = sorted({0, page.height} | {h[1] for h in rules(page.shapes)[0] if h[2] - h[0] > 0.8 * page.width})
    quiet = [(0, a, page.width, b) for a, b in zip(cuts, cuts[1:])
             if 0.12 * page.height < b - a < 0.75 * page.height and silent((0, a, page.width, b), 40)
             and chars(lines) > 1000]
    found = []
    for box in frames + pictures:
        if any(geo.centre_in(box, q) for q in quiet):
            if not spoken_for(box):
                found.append(box)
        elif box in frames and geo.area(box) >= 0.015 * total and silent(box):
            # a frame that is only the picture's own edge says nothing: there must be more to the box than that
            inside = [i for i in images if geo.centre_in(i, box) and 0.2 * geo.area(box) < geo.area(i) < 0.8 * geo.area(box)]
            paths = sum(geo.centre_in(p, box) for p in drawn)
            if (inside or paths >= 300) and not any(map(spoken_for, inside or [box])):
                found.append(box)
    return found


def reading(lines, prof, colw):
    """Are there columns of running text here: two or more long stacks of lines at text size and at least a column's
    width? Pages of notices and obituaries are set so, in a face of their own; classified columns are narrower."""
    stacks = collections.Counter(round(l.x / 8) for l in lines
                                 if l.size <= prof["body_sizes"][1] and l.w >= 0.95 * colw)
    return sum(n >= 15 for n in stacks.values()) >= 2


def advertisements(page, lines, images, prof, house, colw=190, notices=()):
    """Boxes of the advertisements: large areas of pictures and type the paper does not use for stories.
    notices: the lines of the notices printed on the page, which no advertisement holds."""
    total = page.width * page.height
    foreign = [l for l in lines if stem(l.fam) not in house and len(l.text) > 1]
    own = [l for l in lines if stem(l.fam) in house]

    def listed(box):
        return sum(geo.centre_in(l.box, box) for l in notices) >= 3

    def judge(box, need_type=True):
        if geo.area(box) < 0.03 * total or listed(box) or reading([l for l in lines if geo.centre_in(l.box, box)], prof, colw):
            return False
        mine = [l for l in own if geo.centre_in(l.box, box)]
        other = [l for l in foreign if geo.centre_in(l.box, box)]
        a, b = chars(mine), chars(other)
        if a > max(40, 0.12 * (a + b)) or sum(body_match(l.runs[0], prof) and l.w > 100 for l in mine) > 3:
            return False
        text = "".join(l.text for l in other)
        if text and sum(c.isdigit() for c in text) > 0.3 * len(text):
            return False  # listings and tables
        if b >= 25:
            return True
        pictures = [i for i in images if geo.centre_in(i, box) and geo.area(i) > 0.02 * total]
        return (not need_type and bool(pictures) and a == 0 and geo.area(box) > 0.1 * total and not masthead(box)
                and not any(captioned(i, lines, prof, house, page, images) or editorial(i, own, page, prof)
                            for i in pictures))

    def masthead(box):
        return page.num == 1 and box[3] < 0.17 * page.height

    found = artwork(page, lines, images, prof, house)
    # a printed box, or a tinted panel, holding only other people's type
    for s in page.shapes:
        box = s[:4]
        if box[2] - box[0] > 110 and box[3] - box[1] > 110 and geo.area(box) < 0.85 * total and judge(box):
            found.append(box)
    # a reusable form of its own
    forms = collections.defaultdict(list)
    for l in lines:
        if l.obj and l.obj[1]:
            forms[l.obj[1]].append(l)
    if len(forms) > 1:
        for members in sorted(forms.values(), key=len)[:-1]:
            box = geo.union(l.box for l in members)
            if geo.area(box) < 0.7 * total and judge(box):
                found.append(box)
    # pictures and foreign type that lie together
    seeds = [i for i in images if geo.area(i) > 0.004 * total
             and not (geo.area(i) < 0.3 * total and captioned(i, lines, prof, house, page, images))]
    seeds += [l.box for l in foreign]
    for members in geo.clusters(seeds, pad=16):
        group = [seeds[i] for i in members]
        box = geo.union(group)
        # things set close may still go round a column of notices: then take them only where they touch
        parts = [geo.union(group[i] for i in c) for c in geo.clusters(group, pad=2)] if listed(box) else [box]
        found += [p for p in parts if judge(p, need_type=False)]
    # a banner as wide as the page, or a very large picture, that the paper says nothing about
    for i in images:
        wide = i[2] - i[0] > 0.72 * page.width and geo.area(i) > 0.035 * total
        large = i[2] - i[0] > 0.3 * page.width and 0.15 * total < geo.area(i) < 0.8 * total
        if ((wide or large)
                and not captioned(i, lines, prof, house, page, images)
                and not any(geo.centre_in(l.box, i) for l in own) and not masthead(i)
                and not editorial(i, own, page, prof)):
            found.append(i)
    # the rest of an advertisement: panels and pictures set tight against it
    panels = list(images) + [s[:4] for s in page.shapes if s[4] == "fill" and s[2] - s[0] > 100 and s[3] - s[1] > 40]
    grew = True
    while grew:
        grew = False
        for n, a in enumerate(found):
            for p in panels:
                if geo.overlap(p, a) >= 0.98 * geo.area(p) or geo.area(p) > 0.7 * total:
                    continue
                if geo.x_overlap(p, a) < 0.92 * max(p[2] - p[0], a[2] - a[0]) or geo.distance(p, a) > 6:
                    continue
                joined = geo.union([a, p])
                if sum(body_match(l.runs[0], prof) and geo.centre_in(l.box, joined) for l in lines) > 3:
                    continue
                a = found[n] = joined
                grew = True
    # one box for each advertisement
    while True:
        for group in geo.clusters(found, pad=-4):
            if len(group) > 1:
                joined = geo.union(found[i] for i in group)
                found = [f for i, f in enumerate(found) if i not in group] + [joined]
                break
        else:
            return found


def photographs(page, lines, images, ads, prof):
    total = page.width * page.height
    out = []
    for b in images:
        w, h = b[2] - b[0], b[3] - b[1]
        if w < 55 or h < 55 or w > 8 * h or h > 8 * w or geo.area(b) > 0.8 * total:
            continue
        if any(geo.overlap(b, a) > 0.6 * geo.area(b) for a in ads):
            continue
        if page.num == 1 and b[3] < 0.17 * page.height and w > 3 * h:
            continue  # the masthead
        if sum(body_match(l.runs[0], prof) and geo.centre_in(l.box, b) for l in lines) >= 5:
            continue  # a tint behind a story
        out.append(b)
    return sorted(out, key=lambda b: (b[1], b[0]))


def nearness(block_box, photo):
    """How likely this block of small type belongs to that picture (lower is better), or None."""
    across = geo.x_overlap(block_box, photo)
    down = geo.y_overlap(block_box, photo)
    options = []
    if across > 20 and -8 <= block_box[1] - photo[3] <= 75:  # under
        options.append(max(0, block_box[1] - photo[3]))
    side = max(block_box[0] - photo[2], photo[0] - block_box[2])
    if down > 8 and -5 <= side <= 45:  # beside
        options.append(20 + side)
    if across > 20 and -5 <= photo[1] - block_box[3] <= 35:  # over
        options.append(40 + photo[1] - block_box[3])
    return min(options, default=None)


def runs_on(block, lines):
    """Is this the head of a run of text rather than a caption? Its last line is full, and more follows at the same
    pitch, size and left edge: in the same face, or in another while the sentence is still open."""
    last = block[-1]
    pitch = last.y - block[-2].y if len(block) > 1 else 1.15 * last.h
    left, right = min(l.x for l in block), max(l.x2 for l in block)
    after = [l for l in lines if l not in block and l.size == last.size and abs(l.x - left) <= 4
             and 0.5 * pitch < l.y - last.y <= 1.25 * pitch]
    return any(last.x2 - left >= 0.75 * (max(right, l.x2) - left) and  # ragged text is rarely shorter mid-run
               (l.fam == last.fam and len(block) > 1 or not STOP.search(last.text)) for l in after)


def captions(lines, photos, prof, colw):
    """-> ({photo index: [caption lines]}, {photo index: [credit lines]})"""
    small = prof["body_sizes"][1] + 1

    def is_credit(l):
        return l.size <= small and (prof.face("credit_faces", l.fam, l.size)
                                    or (len(l.text) < 90 and l.size < prof["body_sizes"][1] and bool(CREDIT.match(l.text))))

    credits, caps, used = collections.defaultdict(list), collections.defaultdict(list), set()
    for l in lines:
        if not is_credit(l):
            continue
        near = [(abs(l.y - p[3]), i) for i, p in enumerate(photos)
                if -30 <= l.y - p[3] <= 55 and p[0] - 35 <= l.cx <= p[2] + 35]
        if near:
            credits[min(near)[1]].append(l)
            used.add(l)

    named = [l for l in lines if l not in used and prof.face("caption_faces", l.fam, l.size)
             and not re.match(r"(?i)by\s", l.text) and not LEADERS.search(l.text)]
    blocks = stack(named, 0.9, lambda a, b: abs(a.size - b.size) <= 1)
    for block in blocks:
        # the lines of a caption that opens in one face and runs on in another
        while True:
            last = block[-1]
            box = geo.union(l.box for l in block)
            more = [l for l in lines if l not in used and l not in block and abs(l.size - last.size) <= 1
                    and not body_match(l.runs[0], prof) and 0 <= l.y - last.y2 + 3 <= 0.6 * l.h + 3
                    and l.x >= box[0] - 8 and l.x2 <= box[2] + 30]
            if not more:
                break
            block.append(more[0])
    taken = set()
    for block in blocks:
        # a column of a face that also sets stories here, far longer than any caption, is one of them, and so is
        # type of that face that merely stands beside a picture
        told = block[0].fam in prof.get("second_faces", ())
        if told and len(block) > 10:
            continue
        box = geo.union(l.box for l in block)
        near = [(d, i) for i, p in enumerate(photos) if (d := nearness(box, p)) is not None
                and not (told and geo.x_overlap(box, p) < 0.5 * (box[2] - box[0]))]
        if near:
            i = min(near)[1]
            caps[i] += [l for l in block if l not in taken]
            taken.update(block)
    # type set unlike a column right under a picture: bold, wider than a column, or centred on a wide picture
    for i, p in enumerate(photos):
        if i in caps:
            continue
        wide = p[2] - p[0]
        under = [l for l in lines if l not in used and l not in taken and l.size <= small
                 and not re.match(r"(?i)by\s", l.text) and -4 <= l.y - p[3] <= 90 and l.x >= p[0] - 12 and l.x2 <= p[2] + 12
                 and (l.bold or l.w > 1.15 * colw or wide > 1.5 * colw and abs(l.cx - (p[0] + p[2]) / 2) < 8 and l.w < wide - 20)]
        for block in stack(under, 0.6, lambda a, b: abs(a.size - b.size) <= 1):
            if block[0].y - p[3] <= 24 and chars(block) > 20 and not runs_on(block, lines):
                caps[i] += block
                taken.update(block)
                break
    # no caption face matched: the small type of another face right under a picture
    for i, p in enumerate(photos):
        if i in caps:
            continue
        under = [l for l in lines if l not in used and l not in taken and l.size < small
                 and not body_match(l.runs[0], prof) and not re.match(r"(?i)by\s", l.text)
                 and -4 <= l.y - p[3] <= 110 and l.x >= p[0] - 10 and l.x2 <= p[2] + 10]
        for block in stack(under, 0.7, lambda a, b: a.fam == b.fam and abs(a.size - b.size) <= 1):
            if block[0].y - p[3] <= 24 and chars(block) > 25 and not runs_on(block, lines):
                caps[i] += block
                taken.update(block)
                break
    return caps, credits


def tables(page, lines, ads, photos, prof):
    """Boxes of listings, charts and other graphics that are not story text."""
    total = page.width * page.height
    free = [l for l in lines if not any(geo.centre_in(l.box, a) for a in ads)]

    def tabular(l):
        solid = l.text.replace(" ", "")
        if re.search(prof["drop"], l.fam):
            return True
        return (not body_match(l.runs[0], prof) and l.size <= prof["body_sizes"][1] + 1
                and sum(c.isdigit() for c in solid) > 0.3 * len(solid))

    rows = [l for l in free if tabular(l)]
    found = []
    for group in geo.clusters([l.box for l in rows], pad=14):
        box = geo.union(rows[i].box for i in group)
        if len(group) >= 8 and geo.area(box) > 0.008 * total:
            found.append(box)
    # drawings: many small paths close together
    paths = [s[:4] for s in page.shapes if s[2] - s[0] < 250 and s[3] - s[1] < 250
             and (s[2] - s[0] > 1 or s[3] - s[1] > 1) and not (s[3] - s[1] <= 6 and s[2] - s[0] >= 60)]
    paths = [p for p in paths if not any(geo.centre_in(p, a) for a in ads + photos)
             and not (page.num == 1 and p[3] < 0.17 * page.height)]
    if len(paths) < 20000:
        for group in geo.clusters(paths, pad=8):
            box = geo.union(paths[i] for i in group)
            if (len(group) >= 40 and box[2] - box[0] > 130 and box[3] - box[1] > 90
                    and sum(body_match(l.runs[0], prof) and geo.centre_in(l.box, box) for l in free) < 4):
                found.append(box)
    while True:
        for group in geo.clusters(found, pad=0):
            if len(group) > 1:
                joined = geo.union(found[i] for i in group)
                found = [f for i, f in enumerate(found) if i not in group] + [joined]
                break
        else:
            return found
