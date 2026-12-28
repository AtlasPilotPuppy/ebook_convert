"""Keep a table as a real table only if it rebuilds cleanly AND a second extractor agrees, else as an image."""
import re
import subprocess

NUMERIC = re.compile(r"^[\s$€£+\-–−—]*\d[\d,.\s]*%?$|^[–—-]+$|^\.\.\.$")


def rows_of(runs, tol=3):
    rows = []
    for r in sorted(runs, key=lambda r: (r.y + r.h / 2, r.x)):
        mid = r.y + r.h / 2
        if rows and abs(rows[-1][0] - mid) <= tol:
            rows[-1][1].append(r)
        else:
            rows.append((mid, [r]))
    return [sorted(cells, key=lambda r: r.x) for _, cells in rows]


def data_rows(runs):
    """Stretches of a line made of 3+ separated cells, at least two of them numbers."""
    out = []
    for line in rows_of(runs):
        chunk = [line[0]]
        for r in line[1:] + [None]:
            if r is not None and r.x - (chunk[-1].x + chunk[-1].w) < 120:
                chunk.append(r)
                continue
            gaps = [b.x - (a.x + a.w) for a, b in zip(chunk, chunk[1:])]
            if len(chunk) >= 3 and min(gaps) >= 5 and sum(bool(NUMERIC.match(c.text.strip())) for c in chunk) >= 2:
                out.append(chunk)
            if r is not None:
                chunk = [r]
    return out


def clusters(rows):
    """Data rows stacked under each other with the same outer edges belong to one table."""
    tables = []
    for row in sorted(rows, key=lambda c: (c[0].y, c[0].x)):
        for t in tables:
            last = t[-1]
            if abs(row[0].x - last[0].x) <= 40 and 0 < row[0].y - last[0].y <= last[0].h * 2.8:
                t.append(row)
                break
        else:
            tables.append([row])
    return [t for t in tables if len(t) >= 4]


def rebuild(table, runs):
    """-> (header, rows, bbox) or raise ValueError saying why it cannot be trusted."""
    spans = []
    for x1, x2 in sorted((c.x, c.x + c.w) for row in table for c in row):
        if spans and x1 <= spans[-1][1] + 2:
            spans[-1][1] = max(spans[-1][1], x2)
        else:
            spans.append([x1, x2])
    n = len(spans)

    def column(r):
        hit = [i for i, (a, b) in enumerate(spans) if min(b, r.x + r.w) - max(a, r.x) > 0]
        return hit[0] if len(hit) == 1 else None

    grid = []
    for row in table:
        cells = [""] * n
        for c in row:
            i = column(c)
            if i is None or cells[i]:
                raise ValueError("a cell does not fit one column")
            cells[i] = c.text.strip()
        if sum(bool(c) for c in cells) < n:
            raise ValueError("a row has a missing cell")
        grid.append(cells)

    x1, x2 = spans[0][0], spans[-1][1]
    y1, y2 = table[0][0].y, max(c.y + c.h for c in table[-1])
    inside = [r for r in runs if y1 - 2 <= r.y and r.y + r.h <= y2 + 2 and r.x < x2 and r.x + r.w > x1]
    if len(inside) != sum(len(row) for row in table):
        raise ValueError("other text sits inside the table")

    header, top = [""] * n, y1
    above = rows_of([r for r in runs if y1 - 60 <= r.y < y1 - 2 and r.x >= x1 - 8 and r.x + r.w <= x2 + 8 and r.size <= 12])
    for line in reversed(above):
        if top - line[0].y > max(line[0].h * 2.8, 26) or any(column(c) is None for c in line):
            break
        for c in line:
            i = column(c)
            header[i] = (c.text.strip() + " " + header[i]).strip()
        top = line[0].y
    if not any(header):
        raise ValueError("no column headings found")
    title, y = [], top
    for line in reversed(rows_of([r for r in runs if top - 110 <= r.y < top - 2 and x1 - 8 <= r.x < x2 and r.size <= 16])):
        if y - line[0].y > 34:
            break
        title.insert(0, " ".join(c.text.strip() for c in line))
        y = line[0].y
    return header, grid, [x1, top, x2, y2], " ".join(title), y


def second_opinion(pdf, page, table_rows, bbox):
    """pdftotext reads the same area its own way; every row must appear there, cells in the same order."""
    x1, y1, x2, y2 = (v / 1.5 for v in bbox)
    out = subprocess.run(["pdftotext", "-layout", "-f", str(page), "-l", str(page), "-x", str(int(x1) - 2),
                          "-y", str(int(y1) - 2), "-W", str(int(x2 - x1) + 4), "-H", str(int(y2 - y1) + 4), pdf, "-"],
                         capture_output=True, text=True).stdout
    seen = {re.sub(r"\s+", "", line) for line in out.splitlines()}
    return all(re.sub(r"\s+", "", "".join(row)) in seen for row in table_rows)


def find(pdf, page, runs):
    """Tables among one page's small type: rebuilt as rows where that can be trusted, else only their box."""
    found = []
    for t in clusters(data_rows(runs)):
        xs = [c.x for row in t for c in row] + [c.x + c.w for row in t for c in row]
        entry = dict(page=page, bbox=[min(xs), t[0][0].y, max(xs), t[-1][0].y + t[-1][0].h], ok=False)
        try:
            header, grid, bbox, title, _ = rebuild(t, runs)
            if not second_opinion(pdf, page, grid, bbox):
                raise ValueError("second extractor disagrees")
            entry.update(ok=True, header=header, rows=grid, bbox=bbox, title=title)
        except ValueError as e:
            entry.update(why=str(e))
        found.append(entry)
    return found
