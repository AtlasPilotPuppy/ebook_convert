# Newspaper PDF to EPUB

Turns a born-digital newspaper PDF into an EPUB with sections, articles, photos with captions, links for
"continued on page N", and the advertisements as their own chapter. Layout does the work; a model is optional.
This is a Python prototype.

## Requirements
- Python 3.12 with Pillow and lxml
- poppler tools: `pdfinfo`, `pdftohtml`, `pdftotext`, `pdftocairo`, `pdftoppm`

## Run
From this directory:

```sh
python3 -m newsparse epub  issue.pdf --profile NAME --model none -o issue.epub --title "Paper 2026-01-02"
python3 -m newsparse parse issue.pdf --profile NAME --model none -o issue.json
```

| Option | Meaning |
|---|---|
| `--profile` | a name in `profiles/` (or in `$NEWS_PROFILES`), or a path to a `.toml` file |
| `--pages 1,3-5` | parse only these pages |
| `--ads include\|exclude` | keep or drop advertisements (default include) |
| `--model none\|lm\|pair` | small local models for doubtful joins (default `none`, see Limits) |

Profiles provided: `chitrib`, `ht`, `latimes`, `nyt`, `usatoday`, `wapo`, `wsj`.

## In the converter (Rust)
The same parser and book are in `ebook-convert-rs`, behind a cargo feature that is off by default:

```sh
cd ../ebook-convert-rs
cargo build --release --features newspaper
target/release/ebook-convert-rs issue.pdf issue.epub --newspaper NAME [--ads include|exclude] [--pages 1,3-5] \
    [--newspaper-json issue.json] [--title T] [--authors "A & B"] [--language en]
```
The profiles of `profiles/` are built into that binary; a path to a `.toml` file or `$NEWS_PROFILES` overrides
them. `--newspaper` makes an EPUB 3 from a PDF and nothing else; `--output-profile` is accepted and changes
nothing. It needs the same poppler tools. There is no model tier.

## Add a publication
The `newspaper-profile` skill walks a coding agent through drafting, testing, tuning and later re-checking a
profile. Install it for Claude Code, Codex or both (it is linked, so it follows this repository):

```sh
sh skills/install.sh            # both, for your user
sh skills/install.sh codex --project ~/some/project
```
Then ask, for example, "set up a profile for the newspaper in ~/papers/". Other tools can be pointed at
`skills/newspaper-profile/SKILL.md`. To do it by hand:

A profile holds everything specific to one paper: which typefaces set body text, headlines and captions, how
continuation lines are worded, where section names appear.

1. Draft it: `python3 tools/draft.py issue.pdf NAME [MODEL] [--pages 12]`. This runs `claude -p` with no tools
   and **sends typeface statistics and short text samples of the paper to a hosted model**. To write one by
   hand instead, `python3 tools/census.py issue.pdf` lists the typefaces with samples (keep its output out of
   the repository) and an existing profile serves as a template.
2. Check the health of a whole issue: `python3 tools/check.py issue.pdf --profile NAME`. Look at stories with
   no headline, stories cut off mid-sentence, text and photos in no story, page pointers followed, and the
   warnings.
3. Look at single pages: `python3 tools/viz.py issue.pdf --profile NAME --page 3 -o /tmp/p3.png` draws every
   typed block and colours body text by article.
4. Edit the TOML, repeat 2 and 3 (`check.py --against OLD.toml` lists what the edit changed over the whole issue),
   and then check an issue of another date.

Faces are lists of `[regex, smallest size, largest size]`. Regexes match the font family name in the PDF.

Then save a baseline from several normal issues (`check.py ... --save profiles/NAME.health.json`, once per issue).
From time to time run `check.py ... --baseline profiles/NAME.health.json` on a recent one: it exits 1 when a figure
is worse than on every saved issue, which is how a redesign shows.

## Measure against answer keys
Data lives outside the repository, in `$NEWS_DATA`, with a `manifest.json` listing the issues.

```sh
python3 tools/select_pages.py $NEWS_DATA --unseen PAPER     # pick tuning and held-out pages, render them
python3 tools/draw_truth.py render.png key.json out.png     # check a key by eye
python3 tools/score.py --split tune --model none -v         # --links also parses whole issues
python3 tools/score.py --split holdout --model none         # totals only
python3 -m unittest discover -s tests                       # synthetic PDFs, no newspaper content
```

The key format is in `TRUTH_FORMAT.md`. Tune on the `tune` split only.

## Compare two implementations
`PARITY.md` describes the stage dumps and the command another parser must offer. `tools/reference.py OUT` writes one
parser's output for every issue, `tools/parity.py A B` compares two such folders, and
`tools/score.py --parser-cmd CMD` scores a command against the answer keys.
`tools/bookcmp.py A.epub B.epub` compares two books of one issue by their contents and checks each for broken XML
and links.

## Optional models
`sidecar/` is a Rust scorer for SmolLM2 135M (`lm`) and BERT base next-sentence (`pair`). Build it with
`cargo build --release` and put `config.json`, `tokenizer.json` and `model.safetensors` for each model in
`~/.cache/news-scorer/lm` and `~/.cache/news-scorer/nsp`. `$NEWS_SCORER` and `$NEWS_SCORER_MODELS` override
the locations. Without them the parser runs on layout alone.

## Limits
- Born-digital PDFs only. There is no OCR, so scanned pages are not supported. English wording is assumed.
- Some PDFs have each page as one flat picture with the text laid over it. Articles still come out, but no photos
  can be cut from them; `check.py` warns about it. Another issue or source of the paper may be built normally.
- Accuracy is much lower for a paper that was never tuned on than for the tuned ones. A new profile needs
  checking and usually hand edits.
- The small models have shown no gain on any keyed page, and on whole issues they made some wrong joins,
  including breaking a story that layout alone had joined correctly. They are off by default.
- Comics, puzzles, death notices, agate tables and graphics are often filed as advertisements or left outside
  stories. On some issues a fifth of loose text and half the photos belong to no story; substantial leftovers
  are listed under "Also in <section>", short ones are dropped.
- Stories with no headline found are collected under "Unplaced pieces".
- A page pointer that is followed leads to a story, but whether it is the right one is only checked on keyed
  pages.
- The EPUBs are checked for structure and links, not with `epubcheck` or on a reading device.

## Content and copyright
This repository is public. Never add newspaper PDFs, renders, extracted text, answer keys or parsed output.
