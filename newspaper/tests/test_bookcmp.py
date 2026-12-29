"""The book comparison, on books of a made-up page."""
import pathlib
import sys
import tempfile
import unittest
import zipfile

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path[:0] = [str(ROOT), str(ROOT / "tools"), str(ROOT / "tests")]

import bookcmp  # noqa: E402
from newsparse import epub, parse, profile  # noqa: E402
from test_parser import pdf_bytes  # noqa: E402


class Compare(unittest.TestCase):
    def test_a_book_equals_itself_and_a_changed_one_does_not(self):
        story = [(40 + 200 * c, 120 + 14 * i, 10, 1, f"plain words of column {c} line {i} go on")
                 for c in range(2) for i in range(20)]
        page = [(40, 80, 30, 2, "A Synthetic Headline")] + story
        prof = profile.make(dict(body="^Times", body_sizes=[14, 16], head="^Helvetica", head_min=30), "test")
        with tempfile.TemporaryDirectory() as d:
            d = pathlib.Path(d)
            (d / "s.pdf").write_bytes(pdf_bytes([page]))
            epub.write(parse.parse(str(d / "s.pdf"), prof, tier="none"), str(d / "a.epub"))
            with zipfile.ZipFile(d / "a.epub") as old, zipfile.ZipFile(d / "b.epub", "w") as new:
                for info in old.infolist():
                    data = old.read(info)
                    if info.filename == "OEBPS/a1.xhtml":
                        data = data.replace(b"column 1 line 3", b"column 1 line 4").replace(b"s0.xhtml", b"no.xhtml")
                    new.writestr(info, data)
            a, b = bookcmp.Book(d / "a.epub"), bookcmp.Book(d / "b.epub")
            self.assertTrue(bookcmp.compare(a, a)[1])
            lines, good = bookcmp.compare(a, b)
            self.assertFalse(good)
            self.assertEqual(b.faults, ["a broken link in a1.xhtml"])
            text = "\n".join(lines)
            self.assertIn("differ: a1.xhtml", text)
            self.assertNotIn("column 1", text)


if __name__ == "__main__":
    unittest.main()
