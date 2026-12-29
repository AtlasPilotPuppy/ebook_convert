"""The parser's intermediate stages as plain JSON, to compare another implementation with this one. Formats:
PARITY.md. Each stage is copied as it is reached, because later steps change lines and frames in place. The
files quote the paper: keep them out of the repository. Nothing here takes part in the parse."""
import json
import os
import pathlib

FORMAT = 1


def num(v):
    return round(v, 4) if isinstance(v, float) else v


def box(b):
    return [num(v) for v in b]


def faces(found):
    return {fam: sorted(sizes) for fam, sizes in sorted(found.items())}


def run(r):
    return dict(x=num(r.x), y=num(r.y), w=num(r.w), h=num(r.h), fam=r.fam, size=r.size, text=r.text,
                order=r.order, bold=r.bold, glue=r.glue)


def line(l):
    return dict(box=box(l.box), fam=l.fam, size=l.size, text=l.text, order=l.order, bold=l.bold,
                runs=[r.order for r in l.runs], obj=list(l.obj) if l.obj else None)


def heading(h):
    return dict(box=box(h.box), text=h.text, size=h.size, lines=[l.order for l in h.lines],
                decks=[[l.order for l in d] for d in h.decks],
                bylines=[dict(box=box(b.box), text=b.text, lines=[l.order for l in b.lines]) for b in h.bylines],
                end=num(h.end), opens=h.opens)


def story(s):
    return dict(head=heading(s.head) if s.head else None,
                frames=[dict(box=box(f.box), order=f.order, obj=list(f.obj) if f.obj else None,
                             lines=[dict(order=l.order, text=l.text, size=l.size, sub=l.sub) for l in f.lines])
                        for f in s.frames])


def block(b, places):
    return dict(type=b.type, box=box(b.box), text=b.text, article=places.get(id(b.article)))


def article(a):
    """A page's article as parse_page made it, before anything is learnt across pages."""
    return dict(section=a.section, headline=a.headline, deck=list(a.deck), byline=a.byline,
                paragraphs=[[p, sub] for p, sub in a.paragraphs],
                images=[dict(box=box(i["box"]), caption=i["caption"], credit=i["credit"],
                             after_paragraph=i["after_paragraph"], page=i["page"]) for i in a.images],
                continues_to=a.continues_to, continued_from=a.continued_from, slug=a.slug, label=a.label,
                digest=a.digest, face=list(a.face) if a.face else None)


class Trace:
    """Collects the stages of one parse; give it to parse.parse, then call write."""

    def __init__(self):
        self.header, self.extracted, self.lined, self.grouped_, self.parsed = {}, [], {}, {}, {}

    def extract(self, pages):
        """The pages as extract.Document.load returns them."""
        self.extracted = [dict(
            page=p.num, width=num(p.width), height=num(p.height), crop=box(p.crop),
            runs=[run(r) for r in p.runs], images=[box(i) for i in p.images],
            shapes=[box(s[:4]) + [s[4]] for s in p.shapes],
            vertical=[dict(box=box(b), text=t) for b, t in p.vertical],
            objects=[[order, *p.objects[order]] for order in sorted(p.objects)]) for p in pages]

    def issue(self, colw, house, second_faces, head_faces, running_heads, banners):
        """What is learnt from all the pages before any one is parsed."""
        self.header = dict(colw=num(colw), house=sorted(house), second_faces=faces(second_faces),
                           head_faces=sorted(head_faces), running_heads=sorted(running_heads), banners=sorted(banners))

    def lines(self, page, colw, page_faces, images, hrules, vrules, lines):
        """A page's printed lines, with what they were built from."""
        self.lined[page] = dict(page=page, colw=num(colw), page_faces=faces(page_faces),
                                images=[box(i) for i in images], hrules=[box(r) for r in hrules],
                                vrules=[box(r) for r in vrules], lines=[line(l) for l in lines])

    def grouped(self, page, headings, stories):
        """The headlines given to group.group and the stories it returned."""
        self.grouped_[page] = dict(page=page, headings=[heading(h) for h in headings],
                                   grouped=[story(s) for s in stories], final=[])

    def final(self, page, stories):
        """The page's stories that become articles, after every later step."""
        self.grouped_[page]["final"] = [story(s) for s in stories]

    def page(self, result):
        """What parse_page returned, copied before the steps over the whole issue change it."""
        places = {id(a): i for i, a in enumerate(result.articles)}
        self.parsed[result.num] = dict(
            page=result.num, folio=result.folio, section=result.section, width=num(result.width),
            height=num(result.height), blocks=[block(b, places) for b in result.blocks],
            articles=[article(a) for a in result.articles], small=[r.order for r in result.small])

    def write(self, directory):
        """extract.json, lines.json, groups.json and pages.json in directory."""
        directory = pathlib.Path(directory)
        os.makedirs(directory, exist_ok=True)
        for stage, body in (("extract", dict(pages=self.extracted)),
                            ("lines", dict(issue=self.header, pages=[v for _, v in sorted(self.lined.items())])),
                            ("groups", dict(pages=[v for _, v in sorted(self.grouped_.items())])),
                            ("pages", dict(pages=[v for _, v in sorted(self.parsed.items())]))):
            with open(directory / f"{stage}.json", "w", encoding="utf-8") as f:
                json.dump(dict(format=FORMAT, stage=stage, **body), f, ensure_ascii=False, separators=(",", ":"))
