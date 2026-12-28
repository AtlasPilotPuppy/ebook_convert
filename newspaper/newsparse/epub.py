"""An Issue -> EPUB with Section > headline contents, photographs cut from the page in their place,
advertisements in a section of their own and working "continued" links."""
import collections
import concurrent.futures
import html
import io
import os
import pathlib
import re
import subprocess
import tempfile
import uuid
import zipfile
from xml.etree import ElementTree as ET

from PIL import Image

from . import geometry as geo
from . import extract, tables

E = lambda s: html.escape(extract.CONTROL.sub("", s or ""), quote=True)
CSS = b"""body{margin:0 4%}h1{font-size:1.4em}h2{font-size:1.3em;margin-bottom:.2em}
h3{font-size:1.05em}.deck{font-style:italic}.byline,.nav,.jump{font-size:.8em}p{margin:0;text-indent:1.2em}
.byline,.deck,.nav,.lead,.jump{text-indent:0;margin:.3em 0}img{max-width:100%}table{border-collapse:collapse;font-size:.75em}
.figure{page-break-inside:avoid;break-inside:avoid;margin:.6em 0}.figure img{max-height:80vh}
.caption{text-indent:0;font-size:.75em;margin:.2em 0}.credit{font-size:.8em;color:#777}th,td{border-bottom:1px solid #999;padding:2px 4px;text-align:left}li{margin:.4em 0}"""


class Renders:
    """Pages drawn once each, to cut pictures out of."""

    def __init__(self, pdf, dpi=150):
        self.pdf, self.dpi, self.cache = pdf, dpi, collections.OrderedDict()
        self.ready = {}

    def cut_all(self, wanted):
        """Cut [(page, box)] ahead, drawing each page once, several at a time."""
        boxes = collections.defaultdict(set)
        for num, box in wanted:
            boxes[num].add(tuple(box))

        def one(num):
            im = self.draw(num)
            return [((num, box), self.cut(im, box)) for box in boxes[num]]

        with concurrent.futures.ThreadPoolExecutor(min(8, os.cpu_count() or 2)) as pool:
            for found in pool.map(one, sorted(boxes)):
                self.ready.update(found)

    def draw(self, num):
        with tempfile.TemporaryDirectory() as d:
            # the default PPM, not PNG: the file is temporary, and compressing it took ten times as long as drawing it
            extract.tool(["pdftoppm", "-q", "-r", str(self.dpi), "-f", str(num), "-l", str(num),
                          "-singlefile", self.pdf, os.path.join(d, "p")])
            with Image.open(os.path.join(d, "p.ppm")) as im:
                return im.convert("RGB")

    def page(self, num):
        if num not in self.cache:
            self.cache[num] = self.draw(num)
            while len(self.cache) > 4:
                self.cache.popitem(last=False)
        return self.cache[num]

    def crop(self, num, box):
        return self.ready.get((num, tuple(box))) or self.cut(self.page(num), box)

    def cut(self, im, box):
        k = self.dpi / 72 / extract.K
        x1, y1, x2, y2 = (int(round(v * k)) for v in box)
        return im.crop((max(0, x1), max(0, y1), min(im.width, max(x2, x1 + 1)), min(im.height, max(y2, y1 + 1))))


class Book:
    def __init__(self):
        self.files = {}

    def page(self, path, heading, body):
        doc = ('<?xml version="1.0" encoding="utf-8"?>\n<html xmlns="http://www.w3.org/1999/xhtml" '
               'xmlns:epub="http://www.idpf.org/2007/ops"><head><title>%s</title>'
               '<link rel="stylesheet" type="text/css" href="style.css"/></head><body>%s</body></html>') % (E(heading), body)
        ET.fromstring(doc.encode())  # must be well-formed
        self.files[path] = ("application/xhtml+xml", doc.encode())

    def jpeg(self, path, im, width=1000, quality=65):
        if im.width > width:
            im = im.resize((width, max(1, round(im.height * width / im.width))))
        buf = io.BytesIO()
        im.save(buf, "JPEG", quality=quality, optimize=True)
        self.files[path] = ("image/jpeg", buf.getvalue())


def table_html(book, renders, t, key):
    if t.get("ok"):
        head = "".join(f"<th>{E(c)}</th>" for c in t["header"])
        rows = "".join("<tr>" + "".join(f"<td>{E(c)}</td>" for c in r) + "</tr>" for r in t["rows"])
        cap = f"<caption>{E(t['title'])}</caption>" if t.get("title") else ""
        return f"<table>{cap}<thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table>"
    book.jpeg(f"img/{key}.jpg", renders.crop(t["page"], t["bbox"]), 1100, 70)
    return f'<p class="lead"><img src="img/{key}.jpg" alt="table or graphic"/></p>'


def page_tables(issue, result):
    """The page's table and graphic boxes, with rows where they could be rebuilt."""
    boxes = [b.box for b in result.blocks if b.type == "table"]
    if not boxes:
        return []
    try:
        built = [t for t in tables.find(issue.pdf, result.num, result.small) if t["ok"]] if result.small else []
    except (OSError, subprocess.SubprocessError, ValueError):
        built = []
    out = []
    for box in boxes:
        inside = [t for t in built if geo.overlap(t["bbox"], box) > 0.8 * geo.area(t["bbox"])]
        covered = sum(geo.area(t["bbox"]) for t in inside)
        if inside and covered > 0.6 * geo.area(box):  # real rows only when they are the whole thing
            out += inside
        else:
            out.append(dict(page=result.num, bbox=box, ok=False))
    return out


def lead(a):
    return next((p for p, sub in a.paragraphs if not sub), "")


def title_of(a):
    return a.headline or (lead(a)[:60] + "…" if lead(a) else "Untitled")


def jump_line(a, direction, want):
    if not want:
        return ""
    words = f"Continued {direction} page {want}" if want not in ("next", "prev") else f"Continued {direction} the {'next' if want == 'next' else 'previous'} page"
    if a.link:
        return f'<p class="jump"><a href="{a.link.id}.xhtml">{E(words)}: {E(title_of(a.link))}</a></p>'
    return f'<p class="jump">{E(words)} (not found in this book)</p>'


def article_body(book, renders, a, tables_here):
    body = f"<h2>{E(title_of(a))}</h2>" + "".join(f'<p class="deck">{E(d)}</p>' for d in a.deck)
    if a.byline:
        body += f'<p class="byline">{E(a.byline)}</p>'
    if not a.joined:
        body += jump_line(a, "from", a.continued_from)
    figures = collections.defaultdict(str)
    for n, image in enumerate(a.images):
        key = f"img/{a.id}-{n}.jpg"
        book.jpeg(key, renders.crop(image["page"], image["box"]))
        under = E(image["caption"]) + (f' <span class="credit">{E(image["credit"])}</span>' if image["credit"] else "")
        under = f'<p class="caption">{under}</p>' if under.strip() else ""
        figures[image["after_paragraph"]] += f'<div class="figure"><img src="{key}" alt="{E(image["caption"] or "photo")}"/>{under}</div>'
    body += figures.pop(0, "")
    for n, (text, sub) in enumerate(a.paragraphs, 1):
        body += f"<h3>{E(text)}</h3>" if sub else f"<p>{E(text)}</p>"
        body += figures.pop(n, "")
    body += "".join(figures.values())
    body += "".join(tables_here)
    if not a.joined:
        body += jump_line(a, "on", a.continues_to)
    elif a.tail_continues:
        body += f'<p class="jump">Continued on page {E(a.tail_continues)}</p>'
    return body


def leftovers(result):
    """What the parse of a page could not give to any story but a reader may miss: pictures, each with the small
    type under it, and passages of prose. -> ([(photo block, caption)], [text])"""
    free = [b for b in result.blocks if b.article is None]
    pictures, used = [], set()
    for p in (b for b in free if b.type == "photo"):
        under = [b for b in free if b.type in ("caption", "credit") and geo.x_overlap(b.box, p.box) > 0
                 and -30 <= b.box[1] - p.box[3] <= 60]
        used.update(map(id, under))
        pictures.append((p, " ".join(b.text for b in sorted(under, key=lambda b: (b.box[1], b.box[0])))))
    passages = [b.text for b in free if b.type in ("other", "caption") and id(b) not in used and len(b.text) >= 300
                and sum(c.isalpha() or c.isspace() for c in b.text) >= 0.85 * len(b.text)]
    return pictures, passages


def write(issue, out, ads=True, title=None):
    title = title or f"{issue.profile.upper()} {re.sub(r'(?i)[.]pdf$', '', pathlib.Path(issue.pdf).name)}"
    book, renders = Book(), Renders(issue.pdf)
    book.files["style.css"] = ("text/css", CSS)

    left = {num: leftovers(r) for num, r in issue.pages.items()}
    renders.cut_all([(i["page"], i["box"]) for a in issue.articles for i in a.images]
                    + [(p.page, p.box) for pictures, _ in left.values() for p, _ in pictures]
                    + [(b.page, b.box) for b in issue.blocks if ads and b.type == "ad" or b.type == "table"])

    attached, loose = collections.defaultdict(list), []
    for num in sorted(issue.pages):
        result = issue.pages[num]
        for i, t in enumerate(page_tables(issue, result)):
            piece = table_html(book, renders, t, f"t{num}-{i}")
            home = next((a for a in issue.articles if any(
                b.type == "body" and b.page == num and geo.x_overlap(b.box, t["bbox"]) > 0
                and geo.distance(b.box, t["bbox"]) < 20 for b in a.blocks)), None)
            (attached[home] if home else loose).append(piece)

    sections = collections.OrderedDict()
    for a in issue.articles:
        if a.headline:
            sections.setdefault(a.digest or a.section.title(), []).append(a)
    unplaced = [a for a in issue.articles if not a.headline]
    if unplaced:  # kept so nothing is lost, but out of the way of the real contents
        sections["Unplaced pieces"] = unplaced

    pages_of = collections.OrderedDict()
    for num in sorted(issue.pages):
        if any(left[num]):
            pages_of.setdefault(issue.pages[num].section.title(), []).append(num)
    for name in pages_of:
        sections.setdefault(name, [])

    order, toc = [], []
    flat = [a for items in sections.values() for a in items]
    following = {a: b for a, b in zip(flat, flat[1:])}
    for s_i, (name, items) in enumerate(sections.items()):
        section_path, entries = f"s{s_i}.xhtml", []
        order.append(section_path)
        for a in items:
            path = f"{a.id}.xhtml"
            body = article_body(book, renders, a, attached.get(a, []))
            nxt = f'<a href="{following[a].id}.xhtml">Next</a> · ' if a in following else ""
            body += f'<p class="nav">{nxt}<a href="{section_path}">{E(name)} contents</a> · page {a.page}</p>'
            book.page(path, title_of(a), body)
            order.append(path)
            entries.append((path, title_of(a), lead(a)[:110] + "…"))
        if name in pages_of:
            path, body = f"m{s_i}.xhtml", f"<h2>Also in {E(name)}</h2>"
            for num in pages_of[name]:
                pictures, passages = left[num]
                body += f'<h3>Page {num}</h3>'
                for i, (p, caption) in enumerate(pictures):
                    key = f"img/m{num}-{i}.jpg"
                    book.jpeg(key, renders.crop(p.page, p.box), 800, 60)
                    under = f'<p class="caption">{E(caption)}</p>' if caption else ""
                    body += f'<div class="figure"><img src="{key}" alt="{E(caption or "picture")}"/>{under}</div>'
                body += "".join(f"<p>{E(t)}</p>" for t in passages)
            book.page(path, f"Also in {name}", body + f'<p class="nav"><a href="{section_path}">{E(name)} contents</a></p>')
            order.append(path)
            entries.append((path, "Also on these pages", "Pictures and text that belong to no story"))
        book.page(section_path, name, f"<h1>{E(name)}</h1><ul>" + "".join(
            f'<li><a href="{p}">{E(h)}</a><br/><small>{E(text)}</small></li>' for p, h, text in entries) + "</ul>")
        toc.append((name, section_path, [(p, h) for p, h, _ in entries]))

    if loose:
        book.page("tables.xhtml", "Tables and graphics", "<h1>Tables and graphics</h1>" + "".join(loose))
        order.append("tables.xhtml")
        toc.append(("Tables and graphics", "tables.xhtml", []))
    adverts = [b for num in sorted(issue.pages) for b in issue.pages[num].blocks if b.type == "ad"] if ads else []
    if adverts:
        body = "<h1>Advertisements</h1>"
        for i, b in enumerate(adverts):
            key = f"img/ad{i}.jpg"
            book.jpeg(key, renders.crop(b.page, b.box), 1100, 60)
            body += f'<div class="figure"><img src="{key}" alt="advertisement, page {b.page}"/><p class="caption">Page {b.page}</p></div>'
        book.page("ads.xhtml", "Advertisements", body)
        order.append("ads.xhtml")
        toc.append(("Advertisements", "ads.xhtml", []))

    front = renders.page(min(issue.pages))
    book.jpeg("img/cover.jpg", front, 1000, 72)
    book.jpeg("img/front.jpg", front, 1600, 72)
    book.page("front.xhtml", "First page, as printed", '<p class="lead"><img src="img/front.jpg" alt="The first page"/></p>')
    toc.insert(0, ("First page, as printed", "front.xhtml", []))

    li = "".join(f'<li><a href="{p}">{E(s)}</a>' + (("<ol>" + "".join(f'<li><a href="{q}">{E(h)}</a></li>' for q, h in kids) + "</ol>") if kids else "") + "</li>"
                 for s, p, kids in toc)
    book.page("nav.xhtml", "Contents", f'<nav epub:type="toc"><h1>Contents</h1><ol>{li}</ol></nav>')

    count = [0]

    def point(label, src, kids=()):
        count[0] += 1
        k = count[0]
        inner = "".join(point(h, q) for q, h in kids)
        return f'<navPoint id="n{k}" playOrder="{k}"><navLabel><text>{E(label)}</text></navLabel><content src="{src}"/>{inner}</navPoint>'

    points = "".join(point(s, p, kids) for s, p, kids in toc)
    book_id = str(uuid.uuid5(uuid.NAMESPACE_URL, title))
    ncx = (f'<?xml version="1.0" encoding="utf-8"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/" version="2005-1">'
           f'<head><meta name="dtb:uid" content="{book_id}"/></head><docTitle><text>{E(title)}</text></docTitle><navMap>{points}</navMap></ncx>')
    ET.fromstring(ncx.encode())
    book.files["toc.ncx"] = ("application/x-dtbncx+xml", ncx.encode())

    ids = {p: f"i{i}" for i, p in enumerate(book.files)}
    manifest = "".join(f'<item id="{ids[p]}" href="{p}" media-type="{m}"' + (' properties="nav"' if p == "nav.xhtml" else "")
                       + (' properties="cover-image"' if p == "img/cover.jpg" else "") + "/>" for p, (m, _) in book.files.items())
    spine = "".join(f'<itemref idref="{ids[p]}"/>' for p in ["front.xhtml", "nav.xhtml"] + order)
    opf = (f'<?xml version="1.0" encoding="utf-8"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="uid">'
           f'<metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="uid">{book_id}</dc:identifier>'
           f'<dc:title>{E(title)}</dc:title><dc:language>en</dc:language><meta property="dcterms:modified">2026-01-01T00:00:00Z</meta>'
           f'<meta name="cover" content="{ids["img/cover.jpg"]}"/></metadata><manifest>{manifest}</manifest>'
           f'<spine toc="{ids["toc.ncx"]}">{spine}</spine></package>')
    ET.fromstring(opf.encode())

    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("mimetype", "application/epub+zip", compress_type=zipfile.ZIP_STORED)
        z.writestr("META-INF/container.xml", '<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">'
                   '<rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>')
        z.writestr("OEBPS/content.opf", opf)
        for p, (_, data) in book.files.items():
            z.writestr("OEBPS/" + p, data)
