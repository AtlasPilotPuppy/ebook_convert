"""python3 -m newsparse parse|epub PDF --profile NAME [--pages 1,3] [--model none|lm|pair] [--ads include|exclude] -o OUT"""
import argparse
import json
import sys

from . import dump, epub, parse, profile


def pages_arg(value):
    out = []
    for part in value.split(","):
        a, _, b = part.partition("-")
        out += range(int(a), int(b or a) + 1)
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(prog="python3 -m newsparse", description="Newspaper PDF to articles (JSON) or EPUB.")
    sub = ap.add_subparsers(dest="command", required=True)
    for name, text in (("parse", "typed blocks and articles as JSON"), ("epub", "a book")):
        p = sub.add_parser(name, help=text)
        p.add_argument("pdf")
        p.add_argument("--profile", required=True, help="name in profiles/ (or NEWS_PROFILES), or a .toml path")
        p.add_argument("--pages", type=pages_arg, help="for example 1,3 or 2-5")
        p.add_argument("--model", choices=["none", "lm", "pair"], default="none", help="small models, asked only about doubtful places (none by default: they showed no gain)")
        p.add_argument("--ads", choices=["include", "exclude"], default="include")
        p.add_argument("-o", "--output", required=True)
        if name == "parse":
            p.add_argument("--dump", metavar="DIR", help="also write the intermediate stages there (PARITY.md)")
        if name == "epub":
            p.add_argument("--title", help="book title; default from the profile and file name")
    args = ap.parse_args(argv)
    try:
        prof = profile.load(args.profile)
        trace = dump.Trace() if getattr(args, "dump", None) else None
        issue = parse.parse(args.pdf, prof, args.pages, args.model, trace=trace)
        if trace:
            trace.write(args.dump)
    except (FileNotFoundError, ValueError) as e:
        sys.exit(f"newsparse: {e}")
    if args.command == "parse":
        data = parse.to_json(issue)
        if args.ads == "exclude":
            for page in data["pages"]:
                page["blocks"] = [b for b in page["blocks"] if b["type"] != "ad"]
        with open(args.output, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=1)
    else:
        epub.write(issue, args.output, ads=args.ads == "include", title=args.title)
    print(f"{args.output}: {len(issue.pages)} pages, {len(issue.articles)} articles, {issue.seconds:.1f}s, "
          f"model {issue.model} ({issue.model_calls} calls)", file=sys.stderr)


if __name__ == "__main__":
    main()
