"""Scorer unit tests on made-up words and boxes. Run from newspaper/: python3 -m unittest discover -s tests -t ."""
import collections
import pathlib
import sys
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tools")]

import score  # noqa: E402

PX = score.PX


def word(x, y, text, h=10):
    """A word at key-pixel position (x, y), in points like the scorer's own words."""
    return (x * PX, y * PX, (x + 8 * len(text)) * PX, (y + h) * PX, text)


def block(kind, box, article="a1", text=""):
    return dict(type=kind, box=[v * PX for v in box], article=article, text=text)


def article(headline, *paragraphs):
    return dict(id="a1", headline=headline, byline="", paragraphs=list(paragraphs), images=[],
                continues_to=None, continued_from=None)


def run(key, words, blocks, articles):
    tally = collections.defaultdict(lambda: [0, 0])
    score.score_page(key, dict(pages=[dict(page=1, blocks=blocks)], articles=articles), 1, words, tally)
    return tally


class Scoring(unittest.TestCase):
    def test_watermark_pieces_and_closing_pointer_are_not_story_text(self):
        words = [word(10, 10, "alpha"), word(60, 10, "bravo"), word(10, 25, "charlie"), word(80, 20, "on", h=40),
                 word(10, 40, "delta"), word(60, 40, "B9")]
        key = dict(stories=[dict(id="s1", headline="", columns=[[0, 0, 200, 70]], continues_to="B9")])
        tally = run(key, words, [block("body", [0, 0, 200, 70])], [article("", "alpha bravo charlie delta")])
        self.assertEqual(tally["completeness"], [22, 22])
        self.assertEqual(tally["reading_order"], [2, 2])

    def test_story_without_text_is_the_article_under_its_headline(self):
        key = dict(stories=[dict(id="s1", headline="Big storm", columns=[])],
                   photos=[dict(box=[0, 50, 100, 150], story="s1")])
        blocks = [block("headline", [0, 0, 100, 20], text="Big storm"), block("photo", [0, 50, 100, 150])]
        tally = run(key, [], blocks, [article("Big storm arrives")])
        self.assertEqual(tally["photos_story"], [1, 1])
        self.assertEqual(tally["headlines"], [1, 1])

    def test_continuation_headline_counts_after_joining(self):
        key = dict(stories=[dict(id="s1", headline="Storm", columns=[[0, 30, 200, 70]])])
        blocks = [block("headline", [0, 0, 100, 20], text="Storm"), block("body", [0, 30, 200, 70])]
        tally = run(key, [word(10, 35, "alphabet")], blocks, [article("A longer front page line", "alphabet")])
        self.assertEqual(tally["headlines"], [1, 1])

    def test_an_advertisement_holding_story_text_is_not_one(self):
        words = [word(10, 400 + 12 * i, "abcdefghij") for i in range(30)]
        key = dict(stories=[dict(id="s1", headline="", columns=[[0, 390, 200, 780]])], ads=[[0, 0, 600, 300]])
        whole = run(key, words, [block("ad", [0, 0, 600, 800], None)], [])
        self.assertEqual((whole["ad_precision"], whole["ad_recall"]), ([0, 1], [0, 1]))
        exact = run(key, words, [block("ad", [0, 0, 600, 300], None)], [])
        self.assertEqual((exact["ad_precision"], exact["ad_recall"]), ([1, 1], [1, 1]))


if __name__ == "__main__":
    unittest.main()
