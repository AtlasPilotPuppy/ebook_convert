"""Boxes are (x1, y1, x2, y2)."""


def area(b):
    return max(0, b[2] - b[0]) * max(0, b[3] - b[1])


def intersection(a, b):
    return max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3])


def overlap(a, b):
    return area(intersection(a, b))


def union(boxes):
    boxes = list(boxes)
    return (min(b[0] for b in boxes), min(b[1] for b in boxes), max(b[2] for b in boxes), max(b[3] for b in boxes))


def centre_in(a, b, slack=0):
    cx, cy = (a[0] + a[2]) / 2, (a[1] + a[3]) / 2
    return b[0] - slack <= cx <= b[2] + slack and b[1] - slack <= cy <= b[3] + slack


def x_overlap(a, b):
    return min(a[2], b[2]) - max(a[0], b[0])


def y_overlap(a, b):
    return min(a[3], b[3]) - max(a[1], b[1])


def distance(a, b):
    return max(0, -x_overlap(a, b)) + max(0, -y_overlap(a, b))


def iou(a, b):
    i = overlap(a, b)
    return i / (area(a) + area(b) - i) if i else 0.0


def clusters(boxes, pad=0):
    """Indices of boxes that touch (within pad), grouped."""
    parent = list(range(len(boxes)))

    def find(i):
        while parent[i] != i:
            parent[i] = parent[parent[i]]
            i = parent[i]
        return i

    order = sorted(range(len(boxes)), key=lambda i: boxes[i][1])
    for n, i in enumerate(order):
        a = boxes[i]
        for j in order[n + 1:]:
            b = boxes[j]
            if b[1] > a[3] + pad:
                break
            if b[0] <= a[2] + pad and a[0] <= b[2] + pad:
                parent[find(j)] = find(i)
    out = {}
    for i in range(len(boxes)):
        out.setdefault(find(i), []).append(i)
    return list(out.values())
