# Newspaper PDF → EPUB

Turns born-digital newspaper PDFs (multi-column, no tags or bookmarks) into EPUBs you can browse on a
Kobo or Kindle: sections, articles, photos with captions in place, working "continued on page N" links.

## Principles
1. **Layout first.** Drawing order, text objects (BT..ET), ruled lines and boxes, fonts and sizes, spacing,
   indents, short last lines. Reading order is left to right, top to bottom within a story.
2. **A model only where layout cannot decide**, always behind a flag. The parser must work fully without one.
3. **Nothing paper-specific in code.** A publication profile (`profiles/<paper>.toml`) holds it. A model may
   draft a profile from a few pages; the daily parse never needs that model.
4. **Keep a change only if the score says so**, and never tune on held-out pages.

## Layout
- `newsparse/` — the parser and EPUB writer (Python prototype; the Rust port comes after it settles)
- `profiles/` — one TOML per publication
- `tools/` — `census.py`, `draft.py` (profile drafting), `check.py` (health without a key), `score.py`, `viz.py`,
  `select_pages.py` (choose and render pages to key), `draw_truth.py` (check a key by eye)
- `skills/newspaper-profile/` — the skill that creates, tunes and re-checks a profile (`skills/install.sh`)
- `tests/` — synthetic-PDF tests: `python3 -m unittest discover -s tests`
- `sidecar/` — Rust scorer for the small models (SmolLM2 135M, BERT base next-sentence)

Run: `python3 -m newsparse epub|parse ISSUE.pdf --profile NAME [--model none] [--ads include|exclude] -o OUT`.
More in `README.md`.

## Data — never in this repo
This repository is public. Newspaper PDFs, page renders, extracted text, answer keys and parsed output are
copyrighted material: they live in `$NEWS_DATA` (`manifest.json` lists the issues; `truth/` the answer keys).
No personal paths, hostnames or keys in committed files. Tests use synthetic PDFs.

## Blocks
Every page parses into typed blocks, each with a box in PDF points from the top-left of the media box:
`headline, deck, byline, body, caption, credit, photo, ad, table, jump_out, jump_in, section, other`.
Body, headline, deck, byline, caption and photo blocks name their article. Advertisements are detected as
their own blocks and can be included or excluded in the book (`--ads include|exclude`, default include).

## Model tiers
`--model none` (layout only, the default) · `--model pair` (SmolLM2 + BERT) · `--model lm` (SmolLM2 alone).
Asked only about doubtful places: a story that stops mid-sentence with no jump line, or a column with no
headline. Join only when clearly ahead. If the sidecar or its models are absent, fall back to `none`.
A hosted model (Haiku) is a comparison baseline and a profile drafter, never part of the daily run. The Haiku
correction tier is not wired into the code at present.
Measured 2026-12-28: `lm` and `pair` change no score on keyed pages, and on whole issues some of their joins
are wrong. The command-line default is `none`.

## What is scored
Completeness (body lines that reach the book), grouping (lines in the right story, stories wholly right,
line-to-next-line order), headlines, bylines, captions on the right photo, photos in the right story, ad
precision and recall, jump links, seconds per page, model calls per issue. Report each per model tier.
Held-out pages report totals only.

## Conventions
- Python 3.12, standard library plus Pillow and lxml; poppler tools for extraction. No new dependencies
  without asking.
- Strip the DOCTYPE before parsing XML from a PDF.
- Commit or push only when asked. Run `cargo fmt` and `cargo clippy` for the sidecar.
Answer-key and output formats: `TRUTH_FORMAT.md`. `$NEWS_DATA` here is the folder given in your task.
