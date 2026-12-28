"""Just enough PDF reading to look at page content streams (stdlib only).
The file is untrusted: what a stream may unpack to and how far a tree may reach are bounded."""
import re
import zlib

MAX_STREAM = 256 << 20     # one stream, unpacked (a real page full of charts reached 70 MB)
MAX_DOCUMENT = 512 << 20   # all object streams together
MAX_PAGES = 5000

def load(path):
    with open(path, "rb") as f:
        data = f.read()
    objs, taken = {}, 0  # objects do not overlap, so their copies never add up to more than the file
    for m in re.finditer(rb"(?<![0-9])(\d+)\s+(\d+)\s+obj\b", data):
        if m.start() < taken:  # words inside the last object or its stream
            continue
        end = data.find(b"endobj", m.end())
        if end < 0:
            break
        body = data[m.end():end]
        s = re.search(rb"stream\r?\n", body)
        if s:
            start = m.end() + s.end()
            stop = data.find(b"endstream", start)
            if stop < 0:
                break
            taken = max(end, stop)
            objs[int(m.group(1))] = (body[:s.start()], data[start:stop])
        else:
            taken = end
            objs[int(m.group(1))] = (body, None)
    unpacked = 0
    for num, (head, raw) in list(objs.items()):
        if raw is not None and re.search(rb"/Type\s*/ObjStm", head):
            d = inflate(head, raw)
            unpacked += len(d)
            if unpacked > MAX_DOCUMENT:
                raise ValueError("object streams unpack to too much")
            n, first = int(re.search(rb"/N\s+(\d+)", head).group(1)), int(re.search(rb"/First\s+(\d+)", head).group(1))
            nums = [int(x) for x in d[:first].split()]
            if not 0 <= n <= len(nums) // 2:
                raise ValueError("an object stream claims more objects than it lists")
            for i in range(n):
                a = first + nums[2 * i + 1]
                b = first + nums[2 * i + 3] if i + 1 < n else len(d)
                if not first <= a <= b <= len(d):  # else one stretch of bytes could be copied for every object
                    raise ValueError("an object stream's offsets overlap or leave it")
                objs.setdefault(nums[2 * i], (d[a:b], None))
    return objs

def inflate(head, raw):
    if b"FlateDecode" in head:
        d = zlib.decompressobj()
        out = d.decompress(raw, MAX_STREAM)
        if d.unconsumed_tail:
            raise ValueError("a stream unpacks to too much")
        return out
    return raw

def pages(objs):
    root = next(h for h, _ in objs.values() if re.search(rb"/Type\s*/Catalog", h))
    out, seen = [], set()
    def walk(n, depth=0):
        if n in seen or depth > 64 or len(out) >= MAX_PAGES:
            raise ValueError("the page tree loops or is too large")
        seen.add(n)
        head = objs[n][0]
        kids = re.search(rb"/Kids\s*\[([^\]]*)\]", head)
        if kids:
            for k in re.findall(rb"(\d+)\s+0\s+R", kids.group(1)):
                walk(int(k), depth + 1)
        else:
            out.append(n)
    walk(int(re.search(rb"/Pages\s+(\d+)\s+0\s+R", root).group(1)))
    return root, out

def content(objs, page):
    head = objs[page][0]
    m = re.search(rb"/Contents\s*(\[[^\]]*\]|\d+\s+0\s+R)", head)
    refs = [int(x) for x in re.findall(rb"(\d+)\s+0\s+R", m.group(1))]
    if len(refs) == 1 and objs[refs[0]][1] is None:
        refs = [int(x) for x in re.findall(rb"(\d+)\s+0\s+R", objs[refs[0]][0])]
    parts, size = [], 0
    for r in refs:
        parts.append(inflate(*objs[r]))
        size += len(parts[-1])
        if size > MAX_STREAM:
            raise ValueError("a page's content is too large")
    return b"\n".join(parts)
