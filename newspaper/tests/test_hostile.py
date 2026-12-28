"""A PDF is untrusted input: hostile structure must end quickly, not hang or fill memory."""
import pathlib
import sys
import tempfile
import time
import unittest
import zlib
from unittest import mock

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from newsparse import pdfobj, stream  # noqa: E402


def document(*objects):
    body = b"".join(b"%d 0 obj\n%s\nendobj\n" % (n, o) for n, o in enumerate(objects, 1))
    f = tempfile.NamedTemporaryFile(suffix=".pdf", delete=False)
    f.write(b"%PDF-1.4\n" + body + b"%%EOF")
    f.close()
    return f.name


CATALOG, TREE = b"<< /Type /Catalog /Pages 2 0 R >>", b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>"


def streamed(head, data):
    return b"<< %s /Length %d >>\nstream\n%s\nendstream" % (head, len(data), data)


class Hostile(unittest.TestCase):
    def test_a_stream_that_unpacks_without_end_is_refused(self):
        bomb = zlib.compress(b" " * 100000, 9)
        with mock.patch.object(pdfobj, "MAX_STREAM", 1000), self.assertRaises(ValueError):
            pdfobj.inflate(b"/Filter /FlateDecode", bomb)

    def test_a_page_tree_that_loops_is_refused(self):
        path = document(CATALOG, b"<< /Type /Pages /Kids [2 0 R 2 0 R] >>")
        with self.assertRaises(ValueError):
            stream.Doc(path)

    def test_a_form_that_draws_itself_is_read_once(self):
        path = document(CATALOG, TREE,
                        b"<< /Type /Page /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>",
                        streamed(b"", b"/F Do"),
                        streamed(b"/Type /XObject /Subtype /Form /Resources << /XObject << /F 5 0 R >> >>",
                                 b"BT 10 20 Td (x) Tj ET " + b"/F Do " * 50))
        self.assertEqual(stream.Doc(path).shows(1), [(10.0, 20.0, 1, 5)])

    def test_one_form_cannot_draw_text_without_end(self):
        path = document(CATALOG, TREE, b"<< /Type /Page /Contents 4 0 R >>", streamed(b"", b"BT " + b"(x) Tj " * 50 + b"ET"))
        with mock.patch.object(stream, "MAX_SHOWS", 10), self.assertRaises(ValueError):
            stream.Doc(path).shows(1)

    def test_object_offsets_that_overlap_are_refused(self):
        inner = b"7 9 8 0 " + b"x" * 100  # the second object starts before the first
        head = b"/Type /ObjStm /N 2 /First 8"
        with self.assertRaises(ValueError):
            pdfobj.load(document(streamed(head, inner)))

    def test_object_headers_inside_an_object_are_not_copied_again(self):
        nested = b"".join(b" %d 0 obj" % n for n in range(100, 2100)) + b" << >>"
        self.assertEqual(sorted(pdfobj.load(document(nested))), [1])

    def test_long_digit_strings_do_not_backtrack(self):
        started = time.monotonic()
        stream.NUM.match(b"1" * 100000 + b"x")
        stream.PATHS.sub(b"", b"1" * 100000 + b" 2 3 ")
        self.assertLess(time.monotonic() - started, 1.0)


if __name__ == "__main__":
    unittest.main()
