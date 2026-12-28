#!/usr/bin/env python3
"""Draw every typed block on the page, labelled by type and article, so a person can check the parse.
usage: viz.py PDF --profile NAME --page N [--model none|lm|pair] -o OUT.png
       viz.py PDF --json parsed.json --page N -o OUT.png"""
import argparse
import io
import json
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent.parent))

from PIL import Image, ImageDraw, ImageFont

from newsparse import extract, parse

COLORS = dict(headline=(220, 0, 0), deck=(235, 110, 0), byline=(170, 0, 200), body=(0, 90, 220), caption=(0, 140, 0),
              credit=(100, 140, 0), photo=(0, 0, 0), ad=(255, 0, 200), table=(0, 160, 170), jump_out=(150, 90, 0),
              jump_in=(150, 90, 0), section=(90, 90, 90), other=(150, 150, 150))
# body boxes take their article's colour, so grouping can be seen
ARTICLES = [(0, 90, 220), (230, 120, 0), (0, 130, 130), (200, 0, 90), (90, 90, 0), (110, 0, 220), (0, 150, 0), (170, 40, 40)]


def draw(pdf, blocks, page, out, dpi=100):
    png = extract.tool(["pdftoppm", "-q", "-r", str(dpi), "-f", str(page), "-l", str(page), "-png", pdf])
    img = Image.open(io.BytesIO(png)).convert("RGBA")
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    k = dpi / 72
    font = ImageFont.load_default(size=11)
    labels = []
    for b in blocks:
        box = [v * k for v in b["box"]]
        box = [box[0], box[1], max(box[2], box[0] + 2), max(box[3], box[1] + 2)]
        kind, art = b["type"], b.get("article")
        color = ARTICLES[int(art[1:]) % len(ARTICLES)] if kind == "body" and art else COLORS.get(kind, (0, 0, 0))
        d.rectangle(box, outline=color + (255,), fill=None if kind in ("photo", "ad") else color + (35,),
                    width=4 if kind in ("photo", "ad", "headline") else 2)
        labels.append((box[0], box[1], f"{kind} {art}" if art else kind, color))
    for x, y, text, color in labels:
        w = d.textlength(text, font=font)
        d.rectangle([x, y - 6, x + w + 4, y + 7], fill=color + (255,))
        d.text((x + 2, y - 5), text, fill=(255, 255, 255, 255), font=font)
    Image.alpha_composite(img, layer).convert("RGB").save(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("pdf")
    ap.add_argument("--profile")
    ap.add_argument("--json", help="draw an existing parser output instead of parsing")
    ap.add_argument("--page", type=int, required=True)
    ap.add_argument("--model", choices=["none", "lm", "pair"], default="none")
    ap.add_argument("-o", "--output", required=True)
    args = ap.parse_args()
    if args.json:
        data = json.loads(pathlib.Path(args.json).read_text())
    elif args.profile:
        data = parse.to_json(parse.parse(args.pdf, args.profile, [args.page], args.model))
    else:
        ap.error("give --profile or --json")
    blocks = next(p["blocks"] for p in data["pages"] if p["page"] == args.page)
    draw(args.pdf, blocks, args.page, args.output)
    for a in data["articles"]:
        print(f"  {a['id']}: {a['headline'][:60]!r} {len(a['paragraphs'])} paragraphs, {len(a['images'])} images")


if __name__ == "__main__":
    main()
