"""Where each piece of text is drawn, and inside which text object (BT..ET) and reusable form.
Reads the PDF's drawing instructions directly; positions only, no font decoding."""
import re

from . import pdfobj

TOKEN = re.compile(rb"""\((?:\\.|[^\\()]|\((?:\\.|[^\\()])*\))*\)|<<|>>|<[0-9A-Fa-f\s]*>|\[|\]|/[^\s/<>\[\]()]*|%[^\r\n]*|[^\s/<>\[\]()%]+""", re.S)
# written so that a number can be matched in one way only: the file is untrusted, and backtracking is its lever
NUM = re.compile(rb"^[-+]?(\d+(?:\.\d*)?|\.\d+)$")
# runs of path drawing ("12 30 l"): they place no text and can be most of a page, so they are cut before reading
PATHS = re.compile(rb"(?:(?<![^\s])(?:-?(?:\d+(?:\.\d*)?|\.\d+)\s+){2,6}(?:[mlcvy]|re)(?![^\s])\s*)+")
# per page: forms can draw forms many times over, so what is read and found is bounded
MAX_FORMS, MAX_BYTES, MAX_SHOWS = 20000, 512 << 20, 500000
MAX_ARGS, MAX_SAVED = 4096, 1024  # operands waiting for an operator (the last six are used); nested q


def mul(a, b):
    """apply a, then b (PDF row-vector convention)"""
    return [a[0] * b[0] + a[1] * b[2], a[0] * b[1] + a[1] * b[3], a[2] * b[0] + a[3] * b[2], a[2] * b[1] + a[3] * b[3],
            a[4] * b[0] + a[5] * b[2] + b[4], a[4] * b[1] + a[5] * b[3] + b[5]]


class Doc:
    def __init__(self, path):
        self.objs = pdfobj.load(path)
        _, self.pages = pdfobj.pages(self.objs)

    def deref(self, text):
        m = re.fullmatch(rb"\s*(\d+)\s+0\s+R\s*", text)
        return self.objs[int(m.group(1))][0] if m else text

    def xobjects(self, head):
        r = re.search(rb"/Resources\s+(\d+)\s+0\s+R", head)
        res = self.objs[int(r.group(1))][0] if r else head
        x = re.search(rb"/XObject\s+(\d+)\s+0\s+R", res) or re.search(rb"/XObject\s*<<(.*?)>>", res, re.S)
        if not x:
            return {}
        body = self.objs[int(x.group(1))][0] if x.group(1).strip().isdigit() else x.group(1)
        return {n: int(ref) for n, ref in re.findall(rb"/([^\s/<>\[\]]+)\s+(\d+)\s+0\s+R", body)}

    def shows(self, page):
        """[(x, y, bt, form)] in PDF points, in drawing order; page counts from 1"""
        num = self.pages[page - 1]
        out, counter = [], [0]
        self.spent = [0, 0]  # forms drawn, bytes read
        self._run(pdfobj.content(self.objs, num), self.xobjects(self.objs[num][0]), [1, 0, 0, 1, 0, 0], 0, out, counter, ())
        return out

    def _run(self, data, xobj, ctm, form, out, counter, active):
        self.spent[1] += len(data)
        if self.spent[1] > MAX_BYTES:
            raise ValueError("a page draws too much")
        stack, args = [], []
        tm = lm = [1, 0, 0, 1, 0, 0]
        leading, bt = 0.0, 0
        for found in TOKEN.finditer(PATHS.sub(b"", data)):  # one at a time: a list of them would dwarf the page
            t = found.group()
            if len(args) > MAX_ARGS:
                del args[:-16]
            if NUM.match(t):
                args.append(float(t))
                continue
            if t[:1] in b"(</[]%" or t in (b"<<", b">>"):
                if t[:1] == b"/":
                    args.append(t[1:])
                continue
            nums = [a for a in args if isinstance(a, float)]
            if t == b"q" and len(stack) < MAX_SAVED:
                stack.append(ctm)
            elif t == b"Q" and stack:
                ctm = stack.pop()
            elif t == b"cm" and len(nums) >= 6:
                ctm = mul(nums[-6:], ctm)
            elif t == b"BT":
                tm = lm = [1, 0, 0, 1, 0, 0]
                counter[0] += 1
                bt = counter[0]
            elif t == b"TL" and nums:
                leading = nums[-1]
            elif t in (b"Td", b"TD") and len(nums) >= 2:
                if t == b"TD":
                    leading = -nums[-1]
                tm = lm = mul([1, 0, 0, 1, nums[-2], nums[-1]], lm)
            elif t == b"Tm" and len(nums) >= 6:
                tm = lm = nums[-6:]
            elif t == b"T*":
                tm = lm = mul([1, 0, 0, 1, 0, -leading], lm)
            elif t in (b"Tj", b"TJ", b"'", b'"'):
                if t in (b"'", b'"'):
                    tm = lm = mul([1, 0, 0, 1, 0, -leading], lm)
                m = mul(tm, ctm)
                if len(out) >= MAX_SHOWS:
                    raise ValueError("a page draws too much text")
                out.append((m[4], m[5], bt, form))
            elif t == b"Do" and args and len(active) < 6:
                ref = xobj.get(args[-1]) if isinstance(args[-1], bytes) else None
                if ref is not None and ref not in active:  # a form that draws itself is not followed
                    head, raw = self.objs[ref]
                    if raw is not None and re.search(rb"/Subtype\s*/Form", head):
                        mm = re.search(rb"/Matrix\s*\[([^\]]*)\]", head)
                        matrix = [float(v) for v in mm.group(1).split()] if mm else [1, 0, 0, 1, 0, 0]
                        self.spent[0] += 1
                        if self.spent[0] > MAX_FORMS:
                            raise ValueError("a page draws too many forms")
                        self._run(pdfobj.inflate(head, raw), self.xobjects(head) or xobj, mul(matrix, ctm), ref, out, counter,
                                  active + (ref,))
            args = []
