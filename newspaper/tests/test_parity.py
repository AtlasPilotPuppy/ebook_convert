"""The parity tools, on made-up pages: the stage dumps, parity.py and score.py --parser-cmd."""
import json
import pathlib
import shlex
import sys
import tempfile
import unittest

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tools"), str(ROOT / "tests")]

import parity  # noqa: E402
import parsercmd  # noqa: E402
import reference  # noqa: E402
import score  # noqa: E402
from test_parser import pdf_bytes  # noqa: E402

PROFILE = 'body = "Times"\nbody_sizes = [15, 18]\nhead = "Helvetica"\nhead_min = 30\n'


def made_up_page(n=14):
    text = [(60, 140 + 14 * i, 11, 1, f"made up words of line {i} run along the column and") for i in range(n)]
    return [(60, 100, 30, 2, "A MADE UP HEADLINE")] + text


def command(script):
    return shlex.join([sys.executable, "-I", "-c", script])


class Dumps(unittest.TestCase):
    def test_a_parse_writes_every_stage_and_equals_itself(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "made.pdf").write_bytes(pdf_bytes([made_up_page()]))
            (d / "made.toml").write_text(PROFILE)
            for run in ("a", "b"):
                out = d / run / "made" / "one"
                out.mkdir(parents=True)
                args = parsercmd.command(parsercmd.PYTHON, d / "made.pdf", d / "made.toml", out / "parse.json", dump=out)
                code, _, err = parsercmd.execute(args, timeout=120)
                self.assertEqual(code, 0, err)
            stages = {s: json.loads((d / "a/made/one" / f"{s}.json").read_text()) for s in parity.STAGES}
            self.assertGreater(len(stages["extract"]["pages"][0]["runs"]), 10)
            self.assertIn("A MADE UP HEADLINE", [l["text"] for l in stages["lines"]["pages"][0]["lines"]])
            self.assertEqual(stages["groups"]["pages"][0]["final"][0]["head"]["text"], "A MADE UP HEADLINE")
            article, page = stages["parse"]["articles"][0], stages["parse"]["pages"][0]
            self.assertEqual((article["joined"], article["tail_continues"]), (False, None))
            self.assertIn("printed", page)
            self.assertEqual(stages["parse"]["stats"], dict(model="none", model_calls=0))
            (d / "manifest.json").write_text(json.dumps([dict(paper="made", date="one")]))
            (d / "pages.json").write_text("[]")
            report, _ = parity.run(d / "a", d / "b", d)
            self.assertEqual((report.total, set(report.compared.values())), (0, {1}))

    def test_a_reference_is_not_written_into_the_repository(self):
        args = [sys.executable, "-I", str(ROOT / "tools/reference.py"), str(ROOT / "out"), "--data", str(ROOT)]
        code, _, err = parsercmd.execute(args, timeout=60)
        self.assertEqual(code, 2)
        self.assertIn("outside the repository", err)
        self.assertFalse((ROOT / "out").exists())
        self.assertTrue(reference.ROOT == ROOT)


def document(text, x=10.0):
    block = dict(type="body", box=[x, 10.0, 50.0, 20.0], text=text, article="a1")
    return dict(pages=[dict(page=1, printed="A1", blocks=[block])],
                articles=[dict(id="a1", headline="", paragraphs=[text], images=[])])


class Comparing(unittest.TestCase):
    def compare(self, a, b, split, paper="made", listed=None):
        report = parity.Report()
        listed = listed or [dict(paper="made", date="one", page=1, split=split),
                            dict(paper="made", date="two", page=1, split="tune")]
        parity.compare("parse", a, b, paper, "one", parity.held_out(listed), report)
        return report

    def test_boxes_may_differ_by_a_tenth_of_a_point_and_no_more(self):
        self.assertEqual(self.compare(document("a"), document("a", 10.1), "tune").total, 0)
        self.assertEqual(self.compare(document("a"), document("a", 10.3), "tune").total, 1)

    def test_other_numbers_must_be_equal(self):
        a, b = dict(size=14, box=[1, 2, 3, "stroke"]), dict(size=14.05, box=[1, 2, 3, "fill"])
        self.assertEqual([path for path, *_ in parity.differences(a, b, 0.1)], ["size", "box[3]"])

    def test_tune_differences_are_shown(self):
        report = self.compare(document("first words"), document("other words"), "tune")
        self.assertTrue(any("first words" in line for line in report.lines))

    def test_held_out_differences_are_only_counted(self):
        unseen = [dict(paper="made", date="one", page=7, split="holdout")]
        for report in (self.compare(document("first words"), document("other words"), "holdout"),
                       self.compare(document("first words"), document("other words"), None, listed=unseen)):
            self.assertEqual(report.lines, [])
            self.assertEqual((report.total, report.hidden["parse"][0]), (2, 2))

    def test_a_missing_file_is_a_difference(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "manifest.json").write_text(json.dumps([dict(paper="made", date="one")]))
            (d / "pages.json").write_text("[]")
            report, _ = parity.run(d, d, d, ["parse"])
            self.assertEqual(report.total, 2)


class ParserCommand(unittest.TestCase):
    def test_the_output_is_read_from_the_file_or_from_what_is_printed(self):
        printed = "print('{\"pages\": [], \"articles\": []}')"
        written = ("import sys; open(sys.argv[sys.argv.index('-o') + 1], 'w').write("
                   "'{\"pages\": [], \"articles\": [1]}')")
        self.assertEqual(parsercmd.parse(command(printed), "x.pdf", "x"), dict(pages=[], articles=[]))
        self.assertEqual(parsercmd.parse(command(written), "x.pdf", "x")["articles"], [1])

    def test_a_failure_a_timeout_and_nonsense_are_refused(self):
        for script, timeout in (("raise SystemExit(3)", 60), ("print('[]')", 60), ("import time; time.sleep(60)", 0.5)):
            with self.assertRaises(parsercmd.Failed):
                parsercmd.parse(command(script), "x.pdf", "x", timeout=timeout)

    def test_a_failed_command_scores_as_an_empty_parse(self):
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "made.pdf").write_bytes(pdf_bytes([made_up_page()]))
            (d / "truth/tune").mkdir(parents=True)
            (d / "pages.json").write_text(json.dumps(
                [dict(name="made-p1", paper="nyt", page=1, pdf=str(d / "made.pdf"), split="tune")]))
            key = dict(stories=[dict(id="s1", headline="A made up headline", columns=[[0, 150, 600, 500]])])
            (d / "truth/tune/made-p1.json").write_text(json.dumps(key))
            result = score.run(d, "tune", parser_cmd=command("raise SystemExit(1)"))
            self.assertEqual((result["failed"], result["pages"], result["completeness"]), (1, 1, 0.0))


if __name__ == "__main__":
    unittest.main()
