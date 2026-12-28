import pathlib
import sys
import types
import unittest

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent / "tools"))

from check import drifted, flat_pages

GOOD = dict(pages=40, articles=80, body_reaching=99, no_headline=8, cut_off=12, starts_mid=3, unassigned_text=12,
            pointers_followed=95, labels_read=38, photos=50, captioned=40, sections=6)


class Drift(unittest.TestCase):
    def test_a_thinner_issue_of_the_same_paper_is_no_drift(self):
        thin = dict(GOOD, pages=20, articles=38, labels_read=19, photos=24, captioned=19, sections=4, no_headline=14)
        self.assertEqual(drifted(thin, GOOD), [])

    def test_lost_headlines_and_sections_are_named(self):
        worse = drifted(dict(GOOD, no_headline=40, sections=1), GOOD)
        self.assertEqual([w.split()[0] for w in worse], ["no_headline", "sections"])

    def test_a_figure_seen_on_any_saved_issue_is_normal(self):
        weekend = dict(GOOD, sections=2, cut_off=30)
        self.assertEqual(drifted(dict(GOOD, sections=2, cut_off=32), [GOOD, weekend]), [])
        self.assertEqual(drifted(dict(GOOD, cut_off=60), [GOOD, weekend]), ["cut_off 30 -> 60"])

    def test_missing_figures_are_not_compared(self):
        self.assertEqual(drifted(dict(GOOD, pointers_followed=None, photos=0, captioned=0), GOOD), [])

    def test_a_picture_the_size_of_the_page_makes_it_flat(self):
        flat = types.SimpleNamespace(width=900, height=1500, images=[(0, 0, 900, 1500)])
        photo = types.SimpleNamespace(width=900, height=1500, images=[(30, 30, 600, 500)])
        self.assertEqual(flat_pages([flat, photo]), 1)


if __name__ == "__main__":
    unittest.main()
