"""Just enough PDF reading to look at page content streams (stdlib only)."""
import re
import zlib

def load(path):
    with open(path, "rb") as f:
        data = f.read()
    objs = {}
    for m in re.finditer(rb"(?<![0-9])(\d+)\s+(\d+)\s+obj\b", data):
        end = data.find(b"endobj", m.end())
        body = data[m.end():end]
        s = re.search(rb"stream\r?\n", body)
        if s:
            start = m.end() + s.end()
            stop = data.find(b"endstream", start)
            objs[int(m.group(1))] = (body[:s.start()], data[start:stop])
        else:
            objs[int(m.group(1))] = (body, None)
    for num, (head, raw) in list(objs.items()):
        if raw is not None and re.search(rb"/Type\s*/ObjStm", head):
            d = inflate(head, raw)
            n, first = int(re.search(rb"/N\s+(\d+)", head).group(1)), int(re.search(rb"/First\s+(\d+)", head).group(1))
            nums = [int(x) for x in d[:first].split()]
            for i in range(n):
                a = first + nums[2 * i + 1]
                b = first + nums[2 * i + 3] if i + 1 < n else len(d)
                objs.setdefault(nums[2 * i], (d[a:b], None))
    return objs

def inflate(head, raw):
    if b"FlateDecode" in head:
        d = zlib.decompressobj()
        return d.decompress(raw)
    return raw

def pages(objs):
    root = next(h for h, _ in objs.values() if re.search(rb"/Type\s*/Catalog", h))
    out = []
    def walk(n):
        head = objs[n][0]
        kids = re.search(rb"/Kids\s*\[([^\]]*)\]", head)
        if kids:
            for k in re.findall(rb"(\d+)\s+0\s+R", kids.group(1)):
                walk(int(k))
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
    return b"\n".join(inflate(*objs[r]) for r in refs)
