"""Unit tests on synthetic inputs (no newspaper content). Run from newspaper/: python3 -m unittest discover tests"""
import io
import pathlib
import sys
import tempfile
import unittest
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tools")]

from newsparse import briefs, epub, group, jumps, lines, media, model, notices, parse, profile  # noqa: E402
from newsparse.extract import Page, Run, glue, mend, repair, sideways  # noqa: E402
import draft  # noqa: E402
import score  # noqa: E402

PROF = profile.make(dict(body="^Text$", body_sizes=[14, 14], head="^Head$", head_min=20), "test")


def run(x, y, text, w=170, size=14, fam="Text", order=0, h=None, bold=False):
    return Run(x, y, w, h or size + 2, fam, size, text, order, bold)


def pdf_bytes(pages):
    """A tiny PDF: pages = [[(x, y from the top, font size, font 1|2, text)]]"""
    objs = ["<< /Type /Catalog /Pages 2 0 R >>", "", "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>"]
    kids = []
    for page in pages:
        ops = "".join(f"BT /F{f} {size} Tf {x} {800 - y} Td ({text}) Tj ET\n" for x, y, size, f, text in page)
        objs.append(f"<< /Length {len(ops)} >>\nstream\n{ops}endstream")
        objs.append(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents {len(objs)} 0 R "
                    f"/Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> >>")
        kids.append(f"{len(objs)} 0 R")
    objs[1] = f"<< /Type /Pages /Kids [{' '.join(kids)}] /Count {len(kids)} >>"
    out, offsets = io.BytesIO(), []
    out.write(b"%PDF-1.4\n")
    for n, body in enumerate(objs, 1):
        offsets.append(out.tell())
        out.write(f"{n} 0 obj\n{body}\nendobj\n".encode("latin-1"))
    start = out.tell()
    out.write(f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode())
    out.write("".join(f"{o:010d} 00000 n \n" for o in offsets).encode())
    out.write(f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n".encode())
    return out.getvalue()


class Text(unittest.TestCase):
    def test_join_mends_hyphens(self):
        self.assertEqual(lines.join("the cam-", "paign began"), "the campaign began")
        self.assertEqual(lines.join("Coca-", "Cola"), "Coca-Cola")

    def test_ligature_spacing_is_repaired(self):
        r = run(10, 10, "the fi rst day")
        repair([r], [(10, 10, 30, 26, "the"), (34, 10, 39, 26, "fi"), (39, 10, 56, 26, "rst"), (60, 10, 80, 26, "day")])
        self.assertEqual(r.text, "the first day")
        self.assertEqual((r.x, r.w), (10, 70))

    def test_line_does_not_cross_a_rule(self):
        runs = [run(0, 0, "left column", w=100), run(104, 0, "right column", w=100)]
        self.assertEqual(len(lines.build(runs, PROF, 170, [(102, -5, 102, 40)])), 2)

    def test_a_loosely_justified_line_stays_whole(self):
        runs = [run(0, 16 * i, "a full line of the column", w=170, order=i) for i in range(5)]
        runs += [run(0, 80, "the agency", w=60, order=5), run(100, 80, "is", w=12, order=6),
                 run(128, 80, "asking", w=42, order=7)]
        self.assertEqual(lines.build(runs, PROF, 170)[-1].text, "the agency is asking")

    def test_drop_capital_rejoins_its_word(self):
        runs = [run(0, 0, "T", w=24, size=42, h=46), run(27, 2, "he opening line of a story", w=140)]
        self.assertEqual([l.text for l in lines.build(runs, PROF, 170)], ["The opening line of a story"])


class Grouping(unittest.TestCase):
    def test_two_columns_under_one_headline(self):
        body = lines.build([run(x, 100 + 16 * i, f"words of line {i} run on and", order=c * 100 + i)
                            for c, x in enumerate((0, 190)) for i in range(5)], PROF, 170)
        head = lines.build([run(0, 40, "A HEADLINE ACROSS BOTH", w=360, size=30, fam="Head")], PROF, 170)
        heading = group.Heading(head, head[0].box, head[0].text, 30, end=head[0].y2)
        stories = group.group([heading], body, 170, [], [])
        self.assertEqual(len(stories), 1)
        self.assertEqual([f.x for f in stories[0].frames], [0, 190])

    def test_a_wide_rule_divides_stories(self):
        body = lines.build([run(0, y + 16 * i, f"words of line {i}.", order=y + i) for y in (100, 300) for i in range(4)], PROF, 170)
        head = lines.build([run(0, 40, "THE UPPER HEADLINE", w=300, size=30, fam="Head")], PROF, 170)
        heading = group.Heading(head, head[0].box, head[0].text, 30, end=head[0].y2)
        stories = group.group([heading], body, 170, [(0, 220, 500, 221)], [])
        self.assertEqual(sorted(bool(s.head) for s in stories), [False, True])


class Jumps(unittest.TestCase):
    def test_labels(self):
        self.assertEqual(jumps.label("Page A4"), "A4")
        self.assertEqual(jumps.label("P4"), "4")
        self.assertEqual(jumps.label("following page"), "next")

    def test_parts_are_joined(self):
        def article(page, text, **kw):
            return parse.Article(page, "News", paragraphs=[(text, False)], **kw)

        first = article(1, "The harbour council voted on the dredging plan and", headline="Harbour dredging",
                        continues_to="A2", slug="see dredging on A2")
        rest = article(2, "the mayor said the dredging of the harbour would begin.", continued_from="A1",
                       slug="dredging from A1")
        pages = {1: parse.PageResult(1, "A1", "", 1, 1, [], [first]), 2: parse.PageResult(2, "A2", "", 1, 1, [], [rest])}
        out = jumps.stitch([first, rest], pages)
        self.assertEqual(len(out), 1)
        self.assertIn("plan and the mayor", out[0].text)

    def test_model_combination_prefers_the_completing_piece(self):
        scores = model.combine(dict(lm=[-3.0, -3.0]), "the cam-", ["paign began", "The council"])
        self.assertGreater(scores[0] - scores[1], model.MARGIN)


class Score(unittest.TestCase):
    def test_hand_made_key(self):
        words = [(10, 10, 40, 20, "alpha"), (45, 10, 70, 20, "beta"), (10, 22, 50, 32, "gamma")]
        key = dict(stories=[dict(id="s1", headline="Title", columns=[[0, 0, 200, 60]], continues_to="A2")],
                   photos=[], ads=[[300, 300, 400, 400]])
        output = dict(pages=[dict(page=1, blocks=[
            dict(type="body", box=[10, 10, 70, 32], text="", article="a1"),
            dict(type="ad", box=[216, 216, 288, 288], text="", article=None)])],
            articles=[dict(id="a1", headline="Title here", byline="", paragraphs=["alpha beta gamma"], images=[],
                           continues_to="A2", continued_from=None)])
        tally = score.new_tally()
        score.score_page(key, output, 1, words, tally)
        r = score.summarise(tally)
        for metric in ("completeness", "grouping", "stories_right", "reading_order", "headlines", "jumps",
                       "ad_precision", "ad_recall"):
            self.assertEqual(r[metric], 100.0, metric)
        self.assertIsNone(r["bylines"])


def sheet(runs=(), images=(), shapes=(), num=2, vertical=()):
    """An empty broadsheet page to put synthetic things on."""
    return Page(num, 1200.0, 2300.0, (0, 0, 1200, 2300), list(runs), list(images), list(shapes), vertical=list(vertical))


AD_PROF = profile.make(dict(body="^House-Text$", body_sizes=[14, 14], head="^House-Head$", head_min=20,
                            caption_credit=["^House-Credit$", 10, 11]), "test")


def prose(x, y, n, fam="House-Text", w=170, order=0):
    return [run(x, y + 16 * i, f"plain words of line {i} run on and", w=w, fam=fam, order=order + i) for i in range(n)]


def printed(x, y, text, w=170, size=14, fam="Text"):
    return lines.build([run(x, y, text, w=w, size=size, fam=fam)], PROF, 170)[0]


class Continuations(unittest.TestCase):
    def test_every_page_gets_a_label_before_pointers_are_followed(self):
        def pages(*read):
            found = {n: parse.PageResult(n, f, "", 0, 0, [], []) for n, f in enumerate(read, 1)}
            jumps.settle(found)
            return [p.folio for p in found.values()]

        self.assertEqual(pages(None, None, None), ["1", "2", "3"])
        self.assertEqual(pages(None, "A2", None, "B2", None), ["A1", "A2", "B1", "B2", "B3"])
        self.assertEqual(pages("A1", "A2", "4", "B2"), ["A1", "A2", "B1", "B2"])

    def test_a_section_letter_beside_a_bare_number_labels_the_page(self):
        head = [printed(0, 0, "4 The Daily | Section C | Sunday, May 3, 2026", w=300),
                printed(0, 20, "from Page C1", w=90)]
        self.assertEqual(jumps.folio(head, 600, PROF)[0], "C4")

    def test_rules_at_one_height_in_two_columns_stay_apart(self):
        horizontal = group.rules([(200, 50, 300, 51, "fill"), (0, 51, 100, 52, "fill")])[0]
        self.assertEqual(sorted((h[0], h[2]) for h in horizontal), [(0, 100), (200, 300)])

    def test_display_type_high_on_a_page_is_a_headline(self):
        big = printed(0, 40, "HARBOR", w=110, size=36, fam="Head")
        self.assertTrue(parse.carried_over(big, PROF, []))
        small = printed(0, 40, "HARBOR", w=110, size=22, fam="Other")
        self.assertFalse(parse.carried_over(small, PROF, []))
        self.assertTrue(parse.carried_over(small, PROF, [printed(0, 66, "from Page A1", w=90)]))

    def test_a_sentence_running_round_a_column_top_makes_a_subheading(self):
        left = [printed(0, 100, "and so the story goes on without"), printed(0, 400, "an end to the sentence that")]
        self.assertTrue(parse.runs_into((190, 100, 300, 116), left, 170))
        self.assertFalse(parse.runs_into((190, 100, 300, 116), [printed(0, 400, "it ends here.")], 170))

    def test_a_headline_over_a_captioned_picture_is_an_item_that_points_on(self):
        head = group.Heading([], (0, 50, 300, 80), "A STORY TOLD IN A PICTURE", 30, end=80)
        caption = {0: [printed(0, 305, "The scene on Tuesday. A3", w=300)]}
        self.assertEqual(parse.picture_items([head], [(0, 90, 300, 300)], caption, [], PROF), [(head, 0, "A3")])
        plain = {0: [printed(0, 305, "The scene on Tuesday.", w=300)]}
        self.assertEqual(parse.picture_items([head], [(0, 90, 300, 300)], plain, [], PROF), [])

    def test_a_byline_between_two_pieces_of_a_column_belongs_to_the_story(self):
        frames = []
        for y in (100, 200):
            frames.append(group.Frame(printed(0, y, "words of the story")))
            frames[-1].settle()
        self.assertTrue(parse.set_into((20, 130, 150, 185), frames))
        self.assertFalse(parse.set_into((20, 40, 150, 80), frames))

    def test_followed_pointers_are_those_joined_or_linked(self):
        a, b, c = (parse.Article(1, "") for _ in range(3))
        a.joined, b.continues_to, b.link, c.continues_to = True, "2", a, "9"
        self.assertEqual(jumps.followed([a, b, c]), (2, 3))


def story(page, text, **kw):
    return parse.Article(page, "News", paragraphs=[(text, False)], **kw)


def stitched(*articles, labels=None):
    pages = {}
    for a in articles:
        pages.setdefault(a.page, parse.PageResult(a.page, (labels or {}).get(a.page, str(a.page)), "", 1, 1, [], []))
    return jumps.stitch(list(articles), pages)


class Stitching(unittest.TestCase):
    def test_jumps_sharing_a_page_are_paired_by_their_words_not_their_order(self):
        bees = story(1, "Beekeepers in the valley say the wet spring left their hives weak and", headline="Hives struggle",
                     continues_to="2")
        clock = story(1, "Watchmakers were asked to repair the cathedral clock tower and", headline="Clock stops",
                      continues_to="2")
        clock_end = story(2, "the watchmakers opened the cathedral tower.", headline="Cathedral Clocks", continued_from="1")
        bee_end = story(2, "beekeepers fed the weak hives syrup.", headline="Beekeeping", continued_from="1")
        out = stitched(bees, clock, clock_end, bee_end)
        self.assertEqual(len(out), 2)
        self.assertIn("beekeepers fed", out[0].text)
        self.assertIn("watchmakers opened", out[1].text)

    def test_a_story_is_followed_through_every_hop(self):
        first = story(1, "The orchard growers met about the frost and", headline="Frost hits orchards", continues_to="2")
        middle = story(2, "the orchard growers said the frost was early and", headline="Orchards", continued_from="1",
                       continues_to="3")
        last = story(3, "the growers hope the orchards recover.", headline="Orchards", continued_from="2")
        out = stitched(first, middle, last)
        self.assertEqual(len(out), 1)
        self.assertIn("growers hope", out[0].text)
        self.assertEqual(jumps.followed(out), (1, 1))

    def test_nothing_is_joined_or_linked_without_a_word_in_common(self):
        source = story(1, "The council approved a new bridge toll on", headline="Toll approved", continues_to="2")
        others = [story(2, "a violin recital filled the hall.", headline="Recital"),
                  story(2, "bakers reported a flour shortage.", headline="Flour", continued_from="7")]
        out = stitched(source, *others)
        self.assertEqual(len(out), 3)
        self.assertIsNone(source.link)

    def test_a_part_under_a_jump_keyword_needs_no_continued_line(self):
        source = story(1, "The ferry operator Marlow said sailings would go ahead despite", headline="Marlow ferries sail",
                       continues_to="9")
        part = story(9, "the gale warning.", label="MARLOW FERRIES")
        other = story(9, "The library roof leaked overnight.", label="LIBRARY ROOF")
        out = stitched(source, part, other)
        self.assertEqual(out, [source, other])
        self.assertIn("despite the gale", source.text)

    def test_a_spread_is_joined_only_where_the_sentence_runs_over(self):
        def pair(tail):
            left = story(4, "A long account " * 80 + "of the lighthouse, first lit when the keeper was", headline="The light")
            right = story(5, tail + " and his son was six. " + "More of it followed. " * 40)
            left.face = right.face = ("Text", 14)
            return jumps.spreads([left, right])

        self.assertEqual(len(pair("nineteen")), 1)
        self.assertEqual(len(pair("Elsewhere in town")), 2)

    def test_the_front_behind_a_wrapper_of_advertisements_is_page_one(self):
        found = {n: parse.PageResult(n, None, "", 0, 0, [], [object()] if n > 2 else []) for n in range(1, 6)}
        found[4].folio, found[5].folio = "3", "4"
        jumps.settle(found)
        self.assertEqual([found[n].folio for n in range(1, 6)], ["", "", "1", "3", "4"])

    def test_a_page_number_printed_with_a_zero_is_the_plain_number(self):
        self.assertEqual(jumps.folio([printed(560, 0, "03", w=30, size=50)], 600, PROF)[0], "3")


HT_LIKE = profile.make(dict(body="^Text$", body_sizes=[14, 14], head="^Head$", head_min=20,
                            jump_heads=[["^Key$", 16, 16]], teaser=r"\bIn Life, \d[A-Z]$"), "test")


class PageShapes(unittest.TestCase):
    def test_columns_level_with_a_centred_headline_are_its_own(self):
        head = group.Heading([], (125, 40, 615, 80), "A CENTRED HEADLINE", 40, end=80)
        frames = []
        for x in (0, 190, 380, 570):
            frames.append(group.Frame(printed(x, 90, "words of the story")))
            frames[-1].settle()
        frames[1].head = frames[2].head = 0
        group.centred_rows([head], frames, 170, [])
        self.assertEqual([f.head for f in frames], [0, 0, 0, 0])

    def test_a_jump_keyword_opens_a_part_and_the_columns_run_on_under_it(self):
        def column(x, top, n, order):
            return [run(x, top + 16 * i, f"words of line {i} run on and", order=order + i) for i in range(n)]

        body = lines.build(column(0, 100, 20, 0) + column(190, 100, 5, 100) + column(190, 220, 12, 200)
                           + column(380, 100, 20, 300), HT_LIKE, 170)
        keys = lines.build([run(0, 80, "FIRST PART", w=90, size=16, fam="Key"),
                            run(190, 195, "SECOND PART", w=90, size=16, fam="Key")], HT_LIKE, 170)
        heads = parse.make_headings(keys, [], body, [], HT_LIKE, 170, sheet(), [])[0]
        stories = group.group(heads, body, 170, [], [])
        self.assertEqual({s.head.text: sorted({round(f.x) for f in s.frames}) for s in stories},
                         {"FIRST PART": [0, 190], "SECOND PART": [190, 380]})

    def test_a_jump_head_has_the_headless_columns_of_its_ruled_region(self):
        def part(x, top, head=None):
            f = group.Frame(printed(x, top, "words of the story"))
            f.settle()
            return group.Story(head, [f])

        head = group.Heading([], (0, 100, 170, 140), "Jump head", 30, end=140)
        jumped, beside, below = part(0, 150, head), part(190, 110), part(190, 500)
        stories = [jumped, beside, below]
        parse.jumped_columns(stories, {jumped: ("1", "")}, [head], 170, [(0, 400, 900, 401)])
        self.assertEqual(stories, [jumped, below])
        self.assertEqual([round(f.x) for f in jumped.frames], [0, 190])

    def test_a_callout_over_a_heavy_bar_is_not_a_headline(self):
        quote = [printed(0, 100, "Nobody expected the old", size=20), printed(0, 122, "pump to run again.", size=20)]
        rule, bar = (0, 92, 170, 92.5), (0, 150, 170, 156)
        found = parse.pull_quotes(quote, [rule], 170, PROF, [bar])[0]
        self.assertEqual([sorted(l.text for l in q) for q in found], [sorted(l.text for l in quote)])
        self.assertEqual(parse.pull_quotes(quote, [rule], 170, PROF)[0], [])

    def test_a_long_column_in_the_caption_face_with_no_picture_is_story_text(self):
        prof = profile.make(dict(body="^Text$", body_sizes=[14, 14], head="^Head$", head_min=20,
                                 caption_faces=[["^Small$", 12, 12]]), "test")
        page = sheet([run(0, 300 + 14 * i, "plain words of a preview that runs on", size=12, fam="Small") for i in range(14)])
        self.assertEqual(parse.page_faces(page, prof, 170, []), {"Small": {12}})
        self.assertEqual(parse.page_faces(page, prof, 170, [(0, 100, 170, 280)]), {})

    def test_a_captioned_picture_under_its_own_headline_is_an_item(self):
        head = group.Heading([], (0, 50, 400, 90), "Kites over the harbour", 36, end=90)
        caption = {0: [printed(0, 405, "The quay at noon.", w=300)]}
        photo = (0, 100, 420, 400)
        self.assertEqual(parse.lone_pictures([head], [photo], caption, [], [], [], 170, PROF), [(head, 0, None)])
        below = group.Story(None, [group.Frame(printed(0, 440, "words of the story"))])
        below.frames[0].settle()
        self.assertEqual(parse.lone_pictures([head], [photo], caption, [below], [], [], 170, PROF), [])

    def test_a_teaser_box_is_not_a_story(self):
        teaser = story(1, "A potter on her new kiln. In Life, 1D", headline="Fired up")
        real = story(1, "A story that is not an advertisement for a page inside.", headline="Real")
        blocks = [parse.Block("headline", (0, 0, 1, 1), "Fired up", teaser, 1)]
        articles = [teaser, real]
        parse.drop_teasers(articles, blocks, HT_LIKE)
        self.assertEqual(articles, [real])
        self.assertEqual((blocks[0].type, blocks[0].article), ("other", None))


class Notices(unittest.TestCase):
    def page(self, names):
        runs, rules = [], []
        for c, x in enumerate((0, 260)):
            for n in range(3):
                top = 100 + n * 110
                rules.append((x, top - 6, x + 242, top - 5))
                runs.append(run(x, top, names[c * 3 + n], w=90, size=13, fam="Times"))
                runs += [run(x, top + 16 + 12 * i, "a line of the notice, set to the full width", w=242, size=11,
                             fam="Times") for i in range(6)]
        return lines.build(runs, PROF, 190), rules

    def test_columns_of_names_and_text_are_notices(self):
        page, rules = self.page([f"Surname{i}, Given" for i in range(6)])
        found, face = notices.find(page, PROF, 190, rules)
        self.assertEqual((face, len(found)), ("Times", 6))
        self.assertEqual([len(n.columns[0]) for n in found], [6] * 6)

    def test_listings_that_repeat_their_headings_are_not(self):
        page, rules = self.page(["Springfield, ST"] * 6)
        self.assertEqual(notices.find(page, PROF, 190, rules), ([], None))

    def test_a_page_of_telephone_numbers_without_story_text_is_classified(self):
        listed = [printed(0, 16 * i, f"Flat to let, call 98765{i:05d}", w=120, size=9, fam="Small") for i in range(14)]
        self.assertTrue(media.classified(listed, PROF))
        story = [printed(0, 300 + 16 * i, "a long line of the story told on this page") for i in range(5)]
        self.assertFalse(media.classified(listed + story, PROF))
        two = listed + [printed(130, 16 * i, "another column of the listings", w=120, size=9, fam="Small") for i in range(14)]
        self.assertEqual([(c[0], c[2]) for c in media.columns_in((0, 0, 250, 224), two)], [(0, 120), (130, 250)])


class Pictures(unittest.TestCase):
    PICTURE = (100, 800, 700, 1400)

    def ads(self, *extra, vertical=()):
        page = sheet(prose(800, 100, 20) + list(extra), images=[self.PICTURE], vertical=vertical)
        house = media.house_families([page], AD_PROF)
        found = lines.build(page.runs, AD_PROF, 170)
        return media.advertisements(page, found, media.merged_images(page), AD_PROF, house)

    def test_a_large_picture_the_paper_says_nothing_about_is_sold_space(self):
        self.assertEqual(len(self.ads()), 1)

    def test_a_credit_alone_makes_it_editorial(self):
        self.assertEqual(self.ads(run(560, 1403, "PAT DOE/AGENCY", w=130, size=10, fam="House-Credit")), [])

    def test_a_sideways_credit_counts_too(self):
        self.assertEqual(self.ads(vertical=[((702, 1200, 712, 1398), "PAT DOE/AGENCY")]), [])

    def test_the_credit_face_belongs_to_the_house(self):
        page = sheet([run(0, 0, "PAT DOE", size=10, fam="Other-Credit")])
        prof = profile.make(dict(PROF, caption_credit=["^Other-Credit$", 10, 11]), "test")
        self.assertIn(media.stem("Other-Credit"), media.house_families([page], prof))

    def test_a_silent_box_under_the_stories_is_sold_space(self):
        rule, box = (20, 1500, 1180, 1502, "stroke"), (100, 1600, 500, 1900, "stroke")
        runs = prose(40, 100, 40) + prose(250, 100, 40, order=100)
        page = sheet(runs, shapes=[rule, box])
        found = media.advertisements(page, lines.build(runs, AD_PROF, 170), [], AD_PROF, {"House"})
        self.assertEqual(found, [(100, 1600, 500, 1900)])

    def test_sideways_words_are_read_upwards(self):
        level = run(10, 10, "level type")
        turned = [Run(500, 300 - 40 * i, 0, 10, "Small", 10, word, i, False) for i, word in enumerate(("PAT", "DOE"))]
        kept, found = sideways([level] + turned)
        self.assertEqual(kept, [level])
        self.assertEqual([text for _, text in found], ["PAT DOE"])


class Layout(unittest.TestCase):
    def test_bulleted_items_that_point_to_pages_are_stories(self):
        runs = []
        for i, ref in enumerate(("A2", "B3", "")):
            y = 100 + 60 * i
            runs += [run(40, y, "\u25a0 A town council has voted", bold=True, order=3 * i),
                     run(40, y + 16, "to mend the old stone bridge before", order=3 * i + 1),
                     run(40, y + 32, f"the spring floods arrive. {ref}".strip(), w=140, order=3 * i + 2)]
        found, used = briefs.find(lines.build(runs, PROF, 170), PROF, 170)
        self.assertEqual([b.target for b in found], ["A2", "B3", None])
        self.assertEqual(found[0].headline, "A town council has voted")
        self.assertTrue(found[0].text.endswith("floods arrive."))
        self.assertEqual(len(used), 9)
        # the headline is printed inside the item: its box covers the bold first line, not the whole item
        self.assertEqual(found[0].head_box[1], found[0].box[1])
        self.assertLess(found[0].head_box[3], found[0].box[3] - 20)

    def test_one_bulleted_line_is_not_a_digest(self):
        runs = [run(40, 100, "\u25a0 A town council voted to mend the bridge. A2")]
        self.assertEqual(briefs.find(lines.build(runs, PROF, 170), PROF, 170)[0], [])

    def test_type_framed_by_short_rules_is_a_pull_quote(self):
        runs = [run(60, 200 + 24 * i, t, w=100, size=18, fam="Display", order=i)
                for i, t in enumerate(("We never saw", "it coming"))]
        found = lines.build(runs, PROF, 170)
        rule = lambda y: [70, y, 150, y + 1]
        framed, used = parse.pull_quotes(found, [rule(185), rule(265)], 170, PROF)
        self.assertEqual((len(framed), len(framed[0]), len(used)), (1, 2, 2))
        self.assertEqual(parse.pull_quotes(found, [], 170, PROF), ([], []))

    def test_a_second_text_face_is_learnt_from_its_columns(self):
        page = sheet(prose(40, 100, 12, fam="House-Feature"))
        faces = parse.second_faces([page], AD_PROF, {"House"}, 170)
        self.assertEqual(faces, {"House-Feature": [14]})
        self.assertTrue(parse.with_second_faces(AD_PROF, faces)["body"].endswith("(?:House\\-Feature)$"))
        self.assertEqual(parse.second_faces([sheet(prose(40, 100, 4, fam="House-Feature"))], AD_PROF, {"House"}, 170), {})

    def test_a_companion_cut_of_the_headline_face_is_a_headline_face(self):
        page = sheet([run(0, 0, "Plain", size=24, fam="Head-Roman"), run(0, 80, "Very large", size=60, fam="HeadCondensed"),
                      run(0, 200, "Elsewhere", size=60, fam="Stranger")])
        prof = profile.make(dict(PROF, head="^Head-Roman$"), "test")
        self.assertEqual(parse.sibling_heads([page], prof), ["HeadCondensed"])

    def test_a_section_banner_is_centred_at_the_head_of_an_inside_page(self):
        banner = run(540, 80, "GARDENS", w=120, size=36, fam="Banner")
        self.assertTrue(parse.is_banner(banner, sheet(), PROF))
        self.assertFalse(parse.is_banner(banner, sheet(num=1), PROF))
        self.assertFalse(parse.is_banner(run(40, 80, "GARDENS", w=120, size=36, fam="Banner"), sheet(), PROF))


def built(*runs):
    return lines.build(list(runs), PROF, 170)


def head(x, y, text, w=170, size=30):
    found = built(run(x, y, text, w=w, size=size, fam="Head"))
    return group.Heading(found, found[0].box, found[0].text, size, end=found[0].y2)


class Openings(unittest.TestCase):
    """Story openings are not to be read as bylines or captions."""
    SIGNED = profile.make(dict(PROF, byline="^[A-Z][A-Za-z ]+$", byline_faces=[["^Sign$", 12, 14]]), "test")

    def test_a_dateline_with_a_bold_colon_is_not_a_byline(self):
        line = lines.build([run(0, 0, "NEW TOWN", w=60, size=13, fam="Sign"), run(60, 0, ": ", w=4, fam="Sign"),
                            run(64, 0, "Nothing much", w=90)], self.SIGNED, 170)[0]
        self.assertFalse(parse.byline_start(line, self.SIGNED, 170, False))
        signed = lines.build([run(0, 0, "Pat Doe", w=60, fam="Sign")], self.SIGNED, 170)[0]
        self.assertTrue(parse.byline_start(signed, self.SIGNED, 170, False))

    def test_a_small_capital_dateline_takes_the_size_of_its_text(self):
        prof = profile.make(dict(PROF, body="^Text(SC)?$"), "test")
        line = lines.build([run(0, 0, "old town, ca. \u2014", w=130, size=17, fam="TextSC"),
                            run(133, 2, "In it", w=35)], prof, 170)[0]
        self.assertEqual((line.size, line.fam), (14, "Text"))
        self.assertTrue(line.text.startswith("OLD TOWN, CA."))
        self.assertTrue(parse.is_body(line, prof))

    def test_text_that_runs_on_under_a_picture_is_not_its_caption(self):
        found = built(*[run(0, 16 * i, "a full line of running text", order=i) for i in range(6)])
        self.assertTrue(media.runs_on(found[:3], found))
        self.assertFalse(media.runs_on(found, found))
        short = built(run(0, 0, "a caption of two lines that"), run(0, 16, "ends.", w=40),
                      run(0, 32, "Story text starts here and"))
        self.assertFalse(media.runs_on(short[:2], short))

    def test_a_bold_lede_belongs_to_its_story(self):
        found = built(run(0, 0, "Opening words of the story that", bold=True), run(0, 16, "carry on in the plain face"),
                      run(0, 100, "A subheading", w=80, bold=True), run(0, 116, "Then more text follows"))
        self.assertEqual(parse.ledes(found, [found[1], found[3]], PROF), [found[0]])


class Display(unittest.TestCase):
    def test_a_score_between_rules_is_a_kicker_not_a_new_story(self):
        heads = built(run(0, 40, "THE MATCH REPORT HEADLINE", w=300, size=45, fam="Head"),
                      run(40, 120, "HOME 3, AWAY 1", w=90, size=21, fam="Head"))
        signs = [group.Byline([], (40, 170, 130, 186), "By Pat Doe")]
        rules = [(45, 112, 125, 113), (45, 150, 125, 151)]
        mains = parse.make_headings(heads, [], [], signs, PROF, 170, sheet(), rules)[0]
        self.assertEqual((len(mains), len(mains[0].decks)), (1, 1))

    def test_a_signed_quotation_is_a_pull_quote(self):
        found = built(run(20, 100, "\u201cWe never saw", w=300, size=23, fam="Display"),
                      run(40, 126, "it coming.\u201d", w=260, size=23, fam="Display"),
                      run(145, 160, "Pat Doe", w=50, size=13, fam="Name"))
        self.assertEqual([len(q) for q in parse.signed_quotes(found, [], 170, PROF)], [3])
        self.assertEqual(parse.signed_quotes(found[:2], [], 170, PROF), [])

    def test_a_long_column_takes_the_large_type_over_it(self):
        body = built(*[run(0, 100 + 16 * i, "plenty of words in this line of the story", order=i) for i in range(20)])
        title = built(run(0, 50, "Decorated title", w=160, size=30, fam="Fancy"))
        story = group.group([], body, 170, [], [])
        parse.adopt_headlines(story, title + body, PROF, 170, [])
        self.assertEqual(story[0].head.text, "Decorated title")
        story = group.group([], body, 170, [], [])
        doubled = title + built(run(2, 51, "Decrated tile", w=150, size=30, fam="Fancy"))
        parse.adopt_headlines(story, doubled + body, PROF, 170, [])
        self.assertIsNone(story[0].head)

    def test_a_carried_story_takes_the_columns_that_start_under_its_pictures(self):
        first = built(*[run(0, 100 + 16 * i, "text of the first column", order=i) for i in range(50)])
        rest = built(*[run(190, 500 + 16 * i, "text of the next column", order=100 + i) for i in range(20)])
        jumped = group.Story(head(0, 50, "CARRIED"), [group.make_frames(first, 170, [], [])[0]])
        other = group.Story(None, group.make_frames(rest, 170, [], []))
        stories = [jumped, other]
        parse.carried_columns(stories, {jumped: ("A1", "")}, 900, 170, [(0, 400, 500, 401)])
        self.assertEqual(len(stories), 2)
        parse.carried_columns(stories, {jumped: ("A1", "")}, 900, 170, [])
        self.assertEqual((len(stories), [f.x for f in stories[0].frames]), (1, [0, 190]))


class Pages(unittest.TestCase):
    def test_a_face_kept_for_section_names_is_found_wherever_it_sits(self):
        pages = [sheet([run(80, 60, "Gardens", w=200, size=36, fam="Name")], num=n) for n in (2, 3, 4)]
        self.assertEqual(parse.running_faces(pages, PROF), {"Name"})
        self.assertEqual(parse.running_faces(pages[:2], PROF), set())

    def test_a_section_name_is_not_carried_into_the_next_lettered_part(self):
        results = {n: parse.PageResult(n, f, s, 1, 1, [], []) for n, f, s in
                   [(1, "A1", ""), (2, "A2", "WORLD"), (3, "A3", ""), (4, "B1", ""), (5, "B2", ""), (6, "B3", "")]}
        parse.name_sections(results)
        self.assertEqual([r.section for r in results.values()],
                         ["FRONT PAGE", "WORLD", "WORLD", "SECTION B", "SECTION B", "SECTION B"])

    def test_a_classified_page_is_sold_space(self):
        top = run(0, 10, "B8 CLASSIFIED", w=100, size=12, fam="Head-Small")
        small = [run(0, 200 + 14 * i, "notice of a sale at the courthouse", size=11, fam="Small", order=i)
                 for i in range(20)]
        found = built(top, *small)
        self.assertEqual(len(parse.sold_page(found, 2000, PROF)), 20)
        self.assertEqual(parse.sold_page(found[1:], 2000, PROF), [])

    def test_a_picture_in_a_boxed_notice_stays_out_of_the_story_beside_it(self):
        notice = built(*[run(520, 400 + 14 * i, "words of the boxed notice", size=11, fam="Small") for i in range(12)])
        story = group.Story(None, group.make_frames(built(run(0, 100, "story text"), run(0, 116, "more of it")), 170, [], []))
        page = sheet(shapes=[(500, 150, 800, 700, "stroke")])
        self.assertEqual(parse.enclosed((520, 200, 700, 380), page, notice, [story], set()), [])
        self.assertIsNone(parse.enclosed((520, 200, 700, 380), sheet(), notice, [story], set()))

    def test_a_word_cut_after_a_ligature_is_joined(self):
        words = mend([(0, 0, 20, 14, "offi"), (20, 0, 50, 14, "cial"), (54, 0, 70, 14, "of"), (70.05, 20, 90, 34, "fi")])
        self.assertEqual([w[4] for w in words], ["official", "of", "fi"])
        first, second = run(0, 0, "an offi ", w=50), run(50, 0, "cial said", w=60)
        glue([first, second], [(20, 0, 80, 16, "official")])
        self.assertTrue(first.glue)
        self.assertEqual(lines.build([first, second], PROF, 170)[0].text, "an official said")


class Leftovers(unittest.TestCase):
    def test_pictures_and_prose_without_a_story_are_kept(self):
        photo = parse.Block("photo", (100, 100, 400, 300), page=1)
        caption = parse.Block("caption", (100, 310, 400, 330), "A caption.", page=1)
        passage = parse.Block("other", (100, 400, 400, 900), "words that nobody claimed " * 20, page=1)
        figures = parse.Block("other", (500, 400, 800, 900), "12 34 56 78 90 " * 30, page=1)
        result = parse.PageResult(1, "A1", "news", 1200, 2300, [photo, caption, passage, figures], [])
        pictures, passages = epub.leftovers(result)
        self.assertEqual(pictures, [(photo, "A caption.")])
        self.assertEqual(passages, [passage.text])


class Drafting(unittest.TestCase):
    def test_a_pull_quote_face_that_sets_headlines_is_dropped(self):
        styles = {("Display-Italic", 40): {"lines": 9, "chars": 200}}
        self.assertNotIn("pullquote", draft.settle({"pullquote": "Italic", "head_min": 20}, styles))
        self.assertIn("pullquote", draft.settle({"pullquote": "Quote", "head_min": 20}, styles))


class EndToEnd(unittest.TestCase):
    def test_synthetic_pdf_to_json_and_epub(self):
        story = [(40 + 200 * c, 120 + 14 * i, 10, 1, f"plain words of column {c} line {i} go on") for c in range(2) for i in range(20)]
        page = [(40, 80, 30, 2, "A Synthetic Headline")] + story
        prof = profile.make(dict(body="^Times", body_sizes=[14, 16], head="^Helvetica", head_min=30), "test")
        from newsparse import epub
        with tempfile.TemporaryDirectory() as d:
            pdf = pathlib.Path(d) / "s.pdf"
            pdf.write_bytes(pdf_bytes([page]))
            issue = parse.parse(str(pdf), prof, tier="none")
            data = parse.to_json(issue)
            self.assertEqual([a["headline"] for a in data["articles"]], ["A Synthetic Headline"])
            text = " ".join(data["articles"][0]["paragraphs"])
            self.assertLess(text.index("column 0 line 19"), text.index("column 1 line 0"))
            out = pathlib.Path(d) / "s.epub"
            epub.write(issue, str(out))
            with zipfile.ZipFile(out) as z:
                self.assertIn("OEBPS/a1.xhtml", z.namelist())


if __name__ == "__main__":
    unittest.main()
