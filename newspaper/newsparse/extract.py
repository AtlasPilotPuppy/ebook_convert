"""PDF -> pages of text runs, ruled lines, drawn shapes and images, using poppler tools in a temp dir.

Coordinates everywhere inside the package are "units": PDF points x 1.5, from the top-left of the media
box (what `pdftohtml -xml` prints at its default zoom). Font sizes are in the same units. Output converts
to points. PDFs are untrusted: DTDs are stripped, entity resolution is off."""
import bisect
import collections
import concurrent.futures
import dataclasses
import os
import pathlib
import re
import subprocess
import tempfile
import unicodedata
import xml.etree.ElementTree as ET

from lxml import etree

K = 1.5
# ligatures kept as one code point would hide the word from a search
LIGATURES = str.maketrans({chr(c): unicodedata.normalize("NFKC", chr(c)) for c in range(0xFB00, 0xFB07)})
LIGATURE_END = re.compile(r"(?:ffi|ffl|(?<![-\w])(?:fi|fl)|[a-z](?:fi|fl|ff))$")
CONTROL = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f\ud800-\udfff\ufffe\uffff]")


@dataclasses.dataclass(eq=False)
class Run:
    x: float
    y: float
    w: float
    h: float
    fam: str
    size: int
    text: str
    order: int
    bold: bool = False
    glue: bool = False   # the next run on the line carries on this run's last word

    @property
    def x2(self):
        return self.x + self.w

    @property
    def y2(self):
        return self.y + self.h


@dataclasses.dataclass
class Page:
    num: int
    width: float
    height: float
    crop: tuple          # visible area, units
    runs: list
    images: list         # [(x1, y1, x2, y2)]
    shapes: list         # [(x1, y1, x2, y2, "stroke" | "fill")]
    objects: dict = dataclasses.field(default_factory=dict)  # run order -> (text object, form)
    vertical: list = dataclasses.field(default_factory=list)  # [(box, text)] of type set sideways


def tool(args, **kw):
    """Run a poppler tool; its warnings can quote the document, so they are swallowed."""
    return subprocess.run(args, check=True, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=900, **kw).stdout


def clean_xml(raw):
    """Text of an XML file from a PDF: no DTD (so no entity expansion), no control characters."""
    return CONTROL.sub("", re.sub(r"<!DOCTYPE[^>]*>", "", raw))


def page_boxes(pdf):
    """{page: (media box, crop box)} in PDF user space"""
    head = tool(["pdfinfo", pdf]).decode("utf-8", "replace")
    m = re.search(r"^Pages:\s+(\d+)", head, re.M)
    if not m:
        raise ValueError("not a readable PDF")
    out = tool(["pdfinfo", "-f", "1", "-l", m.group(1), "-box", pdf]).decode("utf-8", "replace")
    boxes = collections.defaultdict(dict)
    for n, kind, values in re.findall(r"^Page\s+(\d+)\s+(MediaBox|CropBox):\s+([-\d. ]+)$", out, re.M):
        boxes[int(n)][kind] = [float(v) for v in values.split()]
    return {n: (b["MediaBox"], b["CropBox"]) for n, b in sorted(boxes.items())}


def ranges(numbers):
    """[1,2,3,7] -> [(1,3), (7,7)]"""
    out = []
    for n in sorted(numbers):
        if out and n == out[-1][1] + 1:
            out[-1][1] = n
        else:
            out.append([n, n])
    return [tuple(r) for r in out]


def text_runs(pdf, first, last, work):
    """{page: (width, height, [Run])} from pdftohtml"""
    stem = os.path.join(work, f"t{first}")
    tool(["pdftohtml", "-q", "-xml", "-i", "-nodrm", "-f", str(first), "-l", str(last), pdf, stem])
    with open(stem + ".xml", errors="replace") as f:
        root = ET.fromstring(clean_xml(f.read()))
    fonts, out = {}, {}
    for pg in root.findall("page"):
        for f in pg.findall("fontspec"):
            fonts[f.get("id")] = (f.get("family", "").split("+")[-1], int(float(f.get("size"))))
        width, height, runs = float(pg.get("width")), float(pg.get("height")), []
        for order, t in enumerate(pg.findall("text")):
            fam, size = fonts.get(t.get("font"), ("", 0))
            text = "".join(t.itertext()).replace("\xa0", " ").translate(LIGATURES)
            if text.strip():
                runs.append(Run(float(t.get("left")), float(t.get("top")), float(t.get("width")),
                                float(t.get("height")), fam, size, text, order,
                                bool(t.findall(".//b")) or bool(re.search(r"(?i)bold|black|heavy", fam))))
        out[int(pg.get("number"))] = (width, height, runs)
    return out


def words(pdf, first, last, work):
    """{page: [(x1, y1, x2, y2, word)]} in units, from pdftotext"""
    path = os.path.join(work, f"w{first}.html")
    tool(["pdftotext", "-q", "-bbox", "-f", str(first), "-l", str(last), pdf, path])
    with open(path, errors="replace") as f:
        raw = clean_xml(f.read())
    parser = etree.XMLParser(recover=True, huge_tree=True, resolve_entities=False, no_network=True)
    root = etree.fromstring(raw.encode("utf-8"), parser)
    out, num = {}, first - 1
    for el in root.iter():
        tag = el.tag.rsplit("}", 1)[-1] if isinstance(el.tag, str) else ""
        if tag == "page":
            num += 1
            out[num] = []
        elif tag == "word" and el.text and num in out:
            out[num].append((float(el.get("xMin")) * K, float(el.get("yMin")) * K,
                             float(el.get("xMax")) * K, float(el.get("yMax")) * K, el.text.translate(LIGATURES)))
    return out


def mend(page_words):
    """pdftotext too can cut a word after a ligature, with no space to be seen on the page: join those."""
    out = []
    for w in page_words:
        a = out[-1] if out else None
        if (a and abs(w[1] - a[1]) < 1 and -2 < w[0] - a[2] < 0.04 * (a[3] - a[1]) and w[4][:1].islower()
                and LIGATURE_END.search(a[4])):
            out[-1] = (a[0], a[1], w[2], a[3], a[4] + w[4])
        else:
            out.append(w)
    return out


def glue(runs, page_words):
    """pdftohtml starts a new run after a ligature: mark a run that stops in the middle of a word on the page."""
    ends = [r for r in runs if LIGATURE_END.search(r.text.rstrip())]
    if not ends:
        return
    by_y = sorted(page_words, key=lambda w: (w[1] + w[3]) / 2)
    mids = [(w[1] + w[3]) / 2 for w in by_y]
    for r in ends:
        near = by_y[bisect.bisect_left(mids, r.y - 1):bisect.bisect_right(mids, r.y + r.h + 1)]
        x = r.x + r.w
        r.glue = any(w[0] < x - 2 and w[2] > x + 2 for w in near)


def repair(runs, page_words):
    """pdftohtml splits ligatures ("fi rst"); take the spacing pdftotext sees when the letters agree."""
    by_y = sorted(page_words, key=lambda w: (w[1] + w[3]) / 2)
    mids = [(w[1] + w[3]) / 2 for w in by_y]
    for r in runs:
        near = by_y[bisect.bisect_left(mids, r.y - 1):bisect.bisect_right(mids, r.y + r.h + 1)]
        mine = sorted((w for w in near if r.x - 2 <= (w[0] + w[2]) / 2 <= r.x + r.w + 2), key=lambda w: w[0])
        if not mine:
            continue
        text = mine[0][4]
        for a, b in zip(mine, mine[1:]):
            text += ("" if b[0] - a[2] < 0.5 else " ") + b[4]
        if "".join(text.split()) == "".join(r.text.split()):
            r.text = text + (" " if r.text.endswith(" ") else "")
            # the words' own extent: pdftohtml widens a run by its trailing space
            r.x, r.w = mine[0][0], mine[-1][2] - mine[0][0]


def matrix(value):
    m = re.search(r"matrix\(([^)]*)\)", value or "")
    return [float(v) for v in m.group(1).split(",")] if m else None


def compose(a, b):
    """apply b, then a (SVG matrices)"""
    return [a[0] * b[0] + a[2] * b[1], a[1] * b[0] + a[3] * b[1], a[0] * b[2] + a[2] * b[3],
            a[1] * b[2] + a[3] * b[3], a[0] * b[4] + a[2] * b[5] + a[4], a[1] * b[4] + a[3] * b[5] + a[5]]


def bounds(m, points):
    xs, ys = zip(*points)
    if not m[1] and not m[2]:  # no turn or skew, the usual case: the corners are enough
        x1, x2 = m[0] * min(xs) + m[4], m[0] * max(xs) + m[4]
        y1, y2 = m[3] * min(ys) + m[5], m[3] * max(ys) + m[5]
        return min(x1, x2), min(y1, y2), max(x1, x2), max(y1, y2)
    tx = [m[0] * x + m[2] * y + m[4] for x, y in points]
    ty = [m[1] * x + m[3] * y + m[5] for x, y in points]
    return min(tx), min(ty), max(tx), max(ty)


def path_points(d):
    """The points of SVG path data as pdftocairo writes it: commands and numbers separated by spaces."""
    nums = [float(v) for v in d.split() if v[-1] <= "9"]
    return list(zip(nums[::2], nums[1::2]))


def sideways(runs):
    """Type set on its side (mostly photo credits) comes out as one zero-width run a word, each word higher
    than the one before. -> (the runs that are level, [(box, text)] of the sideways lines)"""
    level = [r for r in runs if r.w >= 0.5]
    lines = []
    for r in sorted((r for r in runs if r.w < 0.5), key=lambda r: (round(r.x / 4), -r.y)):
        last = lines[-1][-1] if lines else None
        if last and abs(r.x - last.x) <= 4 and 0 <= last.y - r.y <= 14 * max(r.h, 1):
            lines[-1].append(r)
        else:
            lines.append([r])
    out = []
    for ws in lines:
        size = max(w.h for w in ws)
        box = (ws[0].x - size, min(w.y for w in ws), ws[0].x + size, max(w.y for w in ws) + size)
        out.append((box, " ".join(" ".join(w.text.split()) for w in ws)))
    return level, out


USE, HREF = "{http://www.w3.org/2000/svg}use", "{http://www.w3.org/1999/xlink}href"


def graphics(pdf, page, media, crop):
    """(shapes, images) of one page, from pdftocairo's SVG (which draws from the crop box)."""
    svg = tool(["pdftocairo", "-svg", "-f", str(page), "-l", str(page), pdf, "-"])
    svg = re.sub(rb'href="data:[^"]*"', b'href=""', svg)  # the pictures themselves are not needed
    root = etree.fromstring(svg, etree.XMLParser(huge_tree=True, resolve_entities=False, no_network=True, recover=True))
    ids = {e.get("id"): e for e in root.iter() if isinstance(e.tag, str) and e.get("id")}
    dx, dy = crop[0] - media[0], media[3] - crop[3]
    shapes, images = [], []

    def place(box, clip):
        x1, y1, x2, y2 = box
        if clip:
            x1, y1, x2, y2 = max(x1, clip[0]), max(y1, clip[1]), min(x2, clip[2]), min(y2, clip[3])
        if x2 < x1 or y2 < y1:
            return None
        return ((x1 + dx) * K, (y1 + dy) * K, (x2 + dx) * K, (y2 + dy) * K)

    def walk(el, m, clip, depth):
        if not isinstance(el.tag, str) or depth > 14:
            return
        tag = el.tag.rsplit("}", 1)[-1]
        if tag in ("defs", "clipPath", "mask", "filter"):
            return
        t = matrix(el.get("transform"))
        if t:
            m = compose(m, t)
        ref = re.match(r"url\(#([^)]+)\)", el.get("clip-path", ""))
        if ref and ref.group(1) in ids:
            pts = [p for c in ids[ref.group(1)].iter() if isinstance(c.tag, str) and c.get("d")
                   for p in path_points(c.get("d"))]
            if pts:
                b = bounds(compose(m, matrix(ids[ref.group(1)].get("transform")) or [1, 0, 0, 1, 0, 0]), pts)
                clip = b if not clip else (max(clip[0], b[0]), max(clip[1], b[1]), min(clip[2], b[2]), min(clip[3], b[3]))
        if tag == "use":
            href = (el.get(HREF) or el.get("href") or "")[1:]
            if href in ids and not href.startswith("glyph"):
                target = ids[href]
                walk(target, compose(m, [1, 0, 0, 1, float(el.get("x", 0)), float(el.get("y", 0))]), clip, depth + 1)
            return
        if tag == "image":
            w, h = float(el.get("width", 0)), float(el.get("height", 0))
            box = place(bounds(m, [(0, 0), (w, 0), (0, h), (w, h)]), clip)
            if box:
                images.append(box)
            return
        if tag in ("path", "rect"):
            style = el.get("style", "") + " fill:" + el.get("fill", "") + " stroke:" + el.get("stroke", "")
            stroke = bool(re.search(r"stroke:\s*(rgb|#)", style))
            white = re.search(r"fill:\s*rgb\(100%,\s*100%,\s*100%\)", style)
            if not (white and not stroke):
                if tag == "rect":
                    x, y = float(el.get("x", 0)), float(el.get("y", 0))
                    w, h = float(el.get("width", 0)), float(el.get("height", 0))
                    parts = [[(x, y), (x + w, y), (x, y + h), (x + w, y + h)]]
                else:  # one path often draws several separate rules: take each piece on its own
                    parts = [path_points(piece) for piece in el.get("d", "").split("M")]
                for pts in parts:
                    if len(set(pts)) < 2:
                        continue
                    box = place(bounds(m, pts), clip)
                    if box:
                        shapes.append(box + ("stroke" if stroke else "fill",))
        for c in el:
            # most of a page is letters drawn as glyphs: they are neither shapes nor pictures
            if c.tag == USE and c.get(HREF, "").startswith("#glyph"):
                continue
            walk(c, m, clip, depth + 1)

    # group paint is inherited by paths that carry none of their own
    walk(root, [1, 0, 0, 1, 0, 0], None, 0)
    return shapes, images


class Document:
    """One PDF; extraction is done for the pages asked for and nothing else."""

    def __init__(self, pdf, pages=None):
        self.pdf = str(pathlib.Path(pdf).resolve())
        self.boxes = page_boxes(self.pdf)
        self.numbers = sorted(n for n in (pages or self.boxes) if n in self.boxes)
        self._stream = None

    def load(self, numbers=None):
        """-> [Page] in page order"""
        numbers = sorted(numbers or self.numbers)
        workers = min(8, os.cpu_count() or 2)
        runs, found = {}, {}
        with tempfile.TemporaryDirectory() as work, concurrent.futures.ThreadPoolExecutor(workers) as pool:
            spans = [(a, min(b, a + 15)) for first, b in ranges(numbers) for a in range(first, b + 1, 16)]
            for part in pool.map(lambda s: text_runs(self.pdf, s[0], s[1], work), spans):
                runs.update(part)
            for part in pool.map(lambda s: words(self.pdf, s[0], s[1], work), spans):
                found.update(part)
            drawn = dict(zip(numbers, pool.map(lambda n: graphics(self.pdf, n, *self.boxes[n]), numbers)))
        out = []
        for n in numbers:
            media, crop = self.boxes[n]
            width, height, rs = runs.get(n, ((media[2] - media[0]) * K, (media[3] - media[1]) * K, []))
            visible = ((crop[0] - media[0]) * K, (media[3] - crop[3]) * K,
                       (crop[2] - media[0]) * K, (media[3] - crop[1]) * K)
            rs = [r for r in rs if visible[0] - 2 <= r.x + r.w / 2 <= visible[2] + 2
                  and visible[1] - 2 <= r.y + r.h / 2 <= visible[3] + 2]
            page_words = mend(found.get(n, []))
            repair(rs, page_words)
            glue(rs, page_words)
            rs, vertical = sideways(rs)
            shapes, images = drawn[n]
            page = Page(n, width, height, visible, rs, images, shapes, vertical=vertical)
            page.objects = self._objects(n, rs)
            out.append(page)
        return out

    def _objects(self, num, runs):
        """run order -> (text object, form) that draws it; empty when the content cannot be read."""
        from . import stream
        try:
            if self._stream is None:
                self._stream = stream.Doc(self.pdf)
            media = self.boxes[num][0]
            shows = sorted(((media[3] - y) * K, (x - media[0]) * K, bt, form) for x, y, bt, form in self._stream.shows(num))
        except Exception:  # damaged, encrypted or unusual content streams: layout evidence still works
            self._stream = False
            return {}
        ys = [s[0] for s in shows]
        out = {}
        for r in runs:
            near = shows[bisect.bisect_left(ys, r.y + r.h * 0.4):bisect.bisect_right(ys, r.y + r.h * 1.15)]
            hit = collections.Counter((bt, form) for _, x, bt, form in near if r.x - 4 <= x < r.x + r.w)
            if hit:
                out[r.order] = hit.most_common(1)[0][0]
        return out
