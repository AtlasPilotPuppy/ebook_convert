#!/usr/bin/env python3
"""Compare two books of one issue by their unzipped contents, and check each on its own.
usage: bookcmp.py REFERENCE.epub OTHER.epub
Checked in each: the zip, well-formed XML, every internal link, manifest and files. Compared: the contents tree (NCX and
navigation document), the reading order, every document (elements, text, link targets), the package's metadata, and
the number and pixel sizes of the pictures. Prints counts and file names only, never text of the books, so it is safe
for held-out pages. Exit 1 on any difference or fault."""
import io
import posixpath
import re
import sys
import zipfile
from xml.etree import ElementTree as ET

from PIL import Image, ImageChops, ImageStat

OPF = "{http://www.idpf.org/2007/opf}"
DC = "{http://purl.org/dc/elements/1.1/}"
NCX = "{http://www.daisy.org/z3986/2005/ncx/}"
XHTML = "{http://www.w3.org/1999/xhtml}"
ROOT = "OEBPS/"
# mean difference per channel, of 255, above which two cuts are not taken for the same picture
ALIKE = 6.0


def xml(data):
    return ET.fromstring(re.sub(rb"<!DOCTYPE[^>]*>", b"", data))


class Book:
    """An EPUB read and checked. faults: what is wrong with it on its own."""

    def __init__(self, path):
        self.faults = []
        with zipfile.ZipFile(path) as z:
            if z.testzip() is not None:
                self.faults.append("a damaged zip entry")
            first = z.infolist()[0]
            if (first.filename, first.compress_type) != ("mimetype", zipfile.ZIP_STORED):
                self.faults.append("mimetype is not first and stored")
            if len(set(z.namelist())) != len(z.namelist()):
                self.faults.append("a name twice in the zip")
            self.data = {n: z.read(n) for n in z.namelist()}
        self.tree = {}
        for name, data in self.data.items():
            if name.endswith((".xhtml", ".opf", ".ncx", ".xml")):
                try:
                    self.tree[name] = xml(data)
                except ET.ParseError:
                    self.faults.append(f"not well-formed: {name}")
        opf = self.tree[ROOT + "content.opf"]
        self.version = opf.get("version")
        items = {i.get("id"): i for i in opf.iter(OPF + "item")}
        self.manifest = {i.get("href"): (i.get("media-type"), i.get("properties")) for i in items.values()}
        self.spine = [items[r.get("idref")].get("href") for r in opf.iter(OPF + "itemref")]
        identifier = next(e.text for e in opf.iter(DC + "identifier") if e.get("id") == opf.get("unique-identifier"))
        self.metadata = {tag: [e.text for e in opf.iter(DC + tag)] for tag in ("title", "language", "creator")}
        self.metadata["identifier"] = identifier
        cover = next((m.get("content") for m in opf.iter(OPF + "meta") if m.get("name") == "cover"), None)
        self.metadata["cover"] = items[cover].get("href") if cover in items else None
        files = {n[len(ROOT):] for n in self.data if n.startswith(ROOT)} - {"content.opf"}
        self.faults += [f"in the manifest and not in the zip: {f}" for f in sorted(set(self.manifest) - files)]
        self.faults += [f"in the zip and not in the manifest: {f}" for f in sorted(files - set(self.manifest))]
        ncx = self.tree[ROOT + "toc.ncx"]
        if next(m.get("content") for m in ncx.iter(NCX + "meta") if m.get("name") == "dtb:uid") != identifier:
            self.faults.append("the NCX has another identifier")
        self.ncx = self.points(ncx.find(NCX + "navMap"))
        nav = next((h for h, (_, p) in self.manifest.items() if p == "nav"), None)
        self.nav = None
        if nav:
            self.nav = self.lists(self.tree[ROOT + nav].find(f".//{XHTML}nav/{XHTML}ol"))
        self.links = []
        for name, tree in self.tree.items():
            if not name.endswith((".xhtml", ".ncx")):
                continue
            for e in tree.iter():
                for key in ("href", "src"):
                    if e.get(key) is not None:
                        self.links.append((name[len(ROOT):], e.get(key)))
        ids = {name[len(ROOT):]: {e.get("id") for e in tree.iter()} for name, tree in self.tree.items()}
        for source, target in self.links:
            path, _, fragment = target.partition("#")
            path = posixpath.normpath(path) if path else source
            if path not in files or fragment and fragment not in ids.get(path, ()):
                self.faults.append(f"a broken link in {source}")

    def points(self, parent):
        return [(p.find(f"{NCX}navLabel/{NCX}text").text, p.find(NCX + "content").get("src"), p.get("playOrder"),
                 self.points(p)) for p in parent.findall(NCX + "navPoint")]

    def lists(self, ol):
        if ol is None:
            return []
        return [(li.find(XHTML + "a").text, li.find(XHTML + "a").get("href"), self.lists(li.find(XHTML + "ol")))
                for li in ol.findall(XHTML + "li")]

    def document(self, href):
        """Elements in order, each with its attributes and text."""
        return [(e.tag, sorted(e.attrib.items()), e.text or "", e.tail or "") for e in self.tree[ROOT + href].iter()]

    def picture(self, href):
        return Image.open(io.BytesIO(self.data[ROOT + href])).convert("RGB")


def count(points):
    return sum(1 + count(p[-1]) for p in points)


def compare(a, b):
    """-> (lines to print, whether all is equal and sound)"""
    out, good = [], True

    def check(label, same, detail=""):
        nonlocal good
        good = good and same
        out.append(f"{'ok  ' if same else 'DIFF'} {label}{detail}")

    for which, book in (("reference", a), ("other", b)):
        check(f"{which} is sound", not book.faults, "".join(f"\n       {f}" for f in book.faults[:10]))
    check("package version", a.version == b.version)
    check("metadata", a.metadata == b.metadata,
          "" if a.metadata == b.metadata else f" ({[k for k in a.metadata if a.metadata[k] != b.metadata.get(k)]})")
    check("manifest (names, types, properties)", a.manifest == b.manifest, f" ({len(a.manifest)} / {len(b.manifest)})")
    check("contents tree (NCX)", a.ncx == b.ncx, f" ({count(a.ncx)} / {count(b.ncx)} entries)")
    check("contents tree (navigation)", a.nav == b.nav)
    check("reading order", a.spine == b.spine, f" ({len(a.spine)} / {len(b.spine)} documents)")
    documents = sorted(h for h, (t, _) in a.manifest.items() if t == "application/xhtml+xml")
    differ = [h for h in documents if h not in b.manifest or a.document(h) != b.document(h)]
    check("documents (elements and text)", not differ,
          f" ({len(documents) - len(differ)}/{len(documents)} equal)" + (f" differ: {' '.join(differ[:8])}" if differ else ""))
    check("link targets", sorted(a.links) == sorted(b.links), f" ({len(a.links)} / {len(b.links)})")
    pictures = sorted(h for h, (t, _) in a.manifest.items() if t.startswith("image/"))
    others = [h for h, (t, _) in b.manifest.items() if t.startswith("image/")]
    check("picture count", len(pictures) == len(others), f" ({len(pictures)} / {len(others)})")
    sizes, unlike, worst = 0, [], 0.0
    for href in pictures:
        if href not in b.manifest:
            continue
        x, y = a.picture(href), b.picture(href)
        if x.size != y.size:
            continue
        sizes += 1
        mean = sum(ImageStat.Stat(ImageChops.difference(x, y)).mean) / 3
        worst = max(worst, mean)
        if mean > ALIKE:
            unlike.append(href)
    check("picture pixel sizes", sizes == len(pictures), f" ({sizes}/{len(pictures)} equal)")
    check("picture content", not unlike, f" (largest mean difference {worst:.2f} of 255)"
          + (f" unlike: {' '.join(unlike[:8])}" if unlike else ""))
    stored = [sum(len(d) for n, d in book.data.items() if n.endswith(".jpg")) for book in (a, b)]
    out.append(f"     picture bytes {stored[0]} / {stored[1]}")
    return out, good


def main(argv=None):
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 2:
        sys.exit(__doc__)
    lines, good = compare(Book(args[0]), Book(args[1]))
    print("\n".join(lines))
    return 0 if good else 1


if __name__ == "__main__":
    sys.exit(main())
