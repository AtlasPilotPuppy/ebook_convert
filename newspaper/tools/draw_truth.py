#!/usr/bin/env python3
"""Draw an answer key back onto its page render, to check it by eye. usage: draw_truth.py RENDER.png KEY.json OUT.png"""
import json, sys

from PIL import Image, ImageDraw

render, key, out = sys.argv[1:4]
img = Image.open(render).convert("RGBA")
layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
d = ImageDraw.Draw(layer)
k = json.load(open(key))


def box(b, color, label=""):
    if not b:
        return
    d.rectangle(b, outline=color + (255,), fill=color + (40,), width=3)
    if label:
        d.text((b[0] + 3, b[1] + 2), label, fill=color + (255,), font_size=18)


colors = [(230, 120, 0), (150, 0, 200), (0, 130, 130), (200, 0, 90), (110, 110, 0), (0, 90, 220), (0, 140, 0), (190, 0, 0)]
for i, s in enumerate(k.get("stories", [])):
    c = colors[i % len(colors)]
    box(s.get("headline_box"), c, f"{s['id']} HEAD")
    box(s.get("deck_box"), c, f"{s['id']} deck")
    box(s.get("byline_box"), c, f"{s['id']} by")
    for n, col in enumerate(s.get("columns", []), 1):
        box(col, c, f"{s['id']}.{n}")
for p in k.get("photos", []):
    box(p.get("box"), (0, 0, 0), f"photo {p.get('story')}")
    box(p.get("caption_box"), (90, 90, 90), "cap")
for a in k.get("ads", []):
    box(a, (255, 0, 255), "AD")
for t in k.get("tables", []):
    box(t, (0, 180, 180), "TABLE")
Image.alpha_composite(img, layer).convert("RGB").save(out)
