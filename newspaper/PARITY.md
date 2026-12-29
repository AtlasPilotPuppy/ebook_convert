# Parity between two parsers

The Python parser is the reference. Another implementation must give the same result, stage by stage, on every
issue of `$NEWS_DATA/manifest.json`. Everything these tools write quotes the papers: it stays outside the repository.

## The command a parser must offer
```
CMD PDF --profile PROFILE [--pages 1,3,5-7] [--model TIER] [--dump DIR] -o OUT.json
```
`CMD` is a command line prefix; it is split as a shell would, and no shell runs it.

| Argument | Meaning |
|---|---|
| `PDF` | the issue; untrusted input |
| `--profile` | a path to a `.toml` file (what the tools pass) or a profile name |
| `--pages` | page numbers from 1, commas and ranges; absent: all. What is learnt from "all the pages" (column width, extra faces) is learnt from **these** pages only, so the output depends on the list |
| `--model` | passed only when a tier other than `none` is asked for; an implementation without models may refuse it |
| `--dump` | also write `extract.json`, `lines.json`, `groups.json` and `pages.json` into this folder, creating it |
| `-o` | write the parse (`TRUTH_FORMAT.md`) there; a command that does not may print it on stdout instead, with nothing else |

Exit 0 means success. Anything else counts as an empty parse, as does running longer than 30 minutes (the command
and its children are killed) or output that is not a parse. Messages go to stderr. An implementation that has only
some stages writes those dumps, and is compared with `--stages`.

The Python parser offers this as `python3 -I tools/pyparser.py`.

## Tools
| Command | Does |
|---|---|
| `tools/reference.py OUT [--parser-cmd CMD]` | runs CMD (default: Python) with `--dump` on every issue, into `OUT/<paper>/<date>/`; `OUT/meta.json` records the commit, poppler version and source hashes; a failed issue leaves `stderr.log` |
| `tools/parity.py A B [--stages extract,lines,groups,pages,parse]` | compares two such folders; exit 1 on any difference or missing file |
| `tools/score.py --split tune\|holdout --parser-cmd CMD [--links]` | the answer-key scores of CMD |

The reference of the Python parser is in `$NEWS_DATA/reference/`.

```sh
python3 -I tools/reference.py /somewhere/outside/rust --parser-cmd '/path/to/binary'
python3 -I tools/parity.py $NEWS_DATA/reference /somewhere/outside/rust --stages extract
```

## Tolerance
Numbers that place things on the page may differ by **0.1 pt**: 0.15 in the dumps, which are in parser units, and 0.1
in `parse.json`, which is in points rounded to one decimal. These are the numbers under the keys `box, x, y, w, h,
width, height, crop, images, shapes, hrules, vrules, colw, end`, also inside lists under them. Everything else is
equal or a difference: strings, sizes, orders, ids, booleans, null, list lengths and list order, and the set of keys.
Two values less than 0.1 pt apart can round at most one step apart, which passes.

## Held-out data
Held out: the pages `pages.json` marks `holdout`, and every page of a paper that has no `tune` page. `parity.py`
only counts differences there, including in articles that have a block on such a page. Do not open the dumps of those
pages to find a fault; reproduce it on tune or unlabelled pages.

## Stage dumps
JSON, UTF-8. Each file has `"format": 1` and `"stage"`. Lengths are in **units** (PDF points x 1.5) from the top-left
of the media box, y downwards; font sizes are in the same units. Floats are rounded to 4 decimals. A box is
`[x1, y1, x2, y2]`. `pages` is in page order.

### extract.json: what layout starts from
`pages[]`: `page`, `width`, `height`, `crop` (visible area),
- `runs[]`: `x, y, w, h, fam` (family without its subset prefix), `size` (integer), `text`, `order` (index of the text
  element on the page), `bold`, `glue` (the next run carries on this run's last word). In `pdftohtml` order, after
  the crop box filter, ligature repair and removal of sideways type.
- `images[]`: boxes, in SVG drawing order.
- `shapes[]`: `[x1, y1, x2, y2, "stroke"|"fill"]`, in SVG drawing order.
- `vertical[]`: `box`, `text`: type set on its side.
- `objects[]`: `[run order, text object, form]`, by run order; only runs that were placed. `text object` counts `BT`
  operators on the page from 1 in execution order (0: drawn outside any); `form` is the object number of the form
  XObject drawing it, 0 for the page itself. Empty when the content streams cannot be read.

### lines.json: printed lines
`issue` (learnt from all pages parsed): `colw` (median column width), `house` (family stems), `second_faces`
(`{family: [sizes]}`), `head_faces` (families added as headline faces), `running_heads`, `banners`; lists sorted.

`pages[]`: `page`, `colw` (this page's), `page_faces` (`{family: [sizes]}` found on this page), and what `lines.build`
was given or preceded it: `images` (merged), `hrules`, `vrules` (rules before advertisements and photos are known), and
`lines[]` as `build` returns them: `box`, `fam`, `size`, `text`, `order` (lowest run order; names the line in
`groups.json`), `bold`, `runs` (run orders, left to right; a drop capital last), `obj` (`[text object, form]` or null).

### groups.json: headlines and stories
`pages[]`:
- `headings[]`: the headlines given to `group.group`. Each: `box`, `text`, `size`, `lines` (line orders), `decks`
  (lists of line orders), `bylines` (`box, text, lines`), `end`, `opens`.
- `grouped[]`: the stories `group.group` returned, in its order. Each: `head` (a heading or null) and `frames[]` in
  reading order: `box`, `order`, `obj`, `lines[]` (`order`, `text`, `size`, `sub`). Text and size are those of that
  moment: a pointer may have been cut off the text, and a subheading has the story's usual size.
- `final[]`: the same for the stories that become articles, after notices are added, columns carried over, headlines
  adopted and short pieces dropped.

A page with no body text has empty `grouped`.

### pages.json: each page on its own
What `parse_page` returned, before page labels, section names and the joining of parts across pages.

`pages[]`: `page`, `folio` (the label read off the page, or null), `section` (as the page names it, or null),
`width`, `height`,
- `blocks[]`: in the order made. `type`, `box`, `text`, `article` (place in `articles`, or null).
- `articles[]`: `section`, `headline`, `deck` (list), `byline`, `paragraphs` (`[text, is subheading]`), `images`
  (`box, caption, credit, after_paragraph, page`), `continues_to`, `continued_from`, `slug`, `label`, `digest`,
  `face` (`[family, size]` or null).
- `small[]`: run orders of the small type inside tables.

## Order of work
1. `--stages extract` equal on every issue.
2. `lines`, `groups`, then `pages`: the first differing stage is where to look. Within it, `issue` values come first.
3. `parse` equal, then `score.py --parser-cmd` equal to the direct scores on both splits, `--links` included.
