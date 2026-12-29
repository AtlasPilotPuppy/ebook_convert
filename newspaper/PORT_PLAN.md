# Plan: port the newspaper parser to Rust, inside ebook-convert-rs

Written 2026-12-28. Nothing here is built yet. The Python parser was still being edited that day, so code is cited by
function, not line. Paths are from the repository root; `newsparse/` and `tools/` are under `newspaper/`.

## Recommendation
- A new crate, `ebook-convert-rs/crates/convert-newspaper`: the parser, plus an `InputPlugin` that builds a
  `BookDocument`. Opt-in with `--newspaper PROFILE`; the existing PDF input stays as it is.
- **Keep poppler for extraction**, run the same commands with the same flags, and use `lopdf` for what
  `pdfobj.py` and `stream.py` do by hand. Change the extractor later, if ever, as a separate measured project.
- Port faithfully first (same output as Python), improve afterwards. No model tiers in the first version.
- Bring it into use outside Calibre first, then through a small dispatcher that sends only listed newspaper PDFs
  to Rust and everything else, unchanged, to stock Calibre.

The reason to port is one tool that is yours. **Do not expect much speed from it** (see "Where the time goes").

## The existing Rust code
`cargo test --workspace` passes (170 tests) and a release build works.

**Reuse:** `InputPlugin`/`OutputPlugin` (`convert-core/src/plugin.rs`); `BookDocument`, whose `TocEntry` already
nests (`book.rs`); `Pipeline`; `ZipBuilder`, which stores `mimetype` uncompressed, and the XML escaping
(`convert-utils`); the EPUB writer's handling of binary images; `clap`, `rayon`, `image`, `zip`, `toml`, `serde`.

**Wrong or missing for this job** (read in the code):
| Where | Problem | Change |
|---|---|---|
| `convert-output-epub/src/writer.rs` `generate_ncx` | **Nested contents are flattened**: depth-first walk, no recursion, `dtb:depth` fixed at 1 | recurse; add a nesting test |
| same, `generate_opf` | EPUB 2.0 only; `epub_version` ignored; no nav document, `properties`, `cover-image` or cover meta | EPUB 3 path, `ManifestItem.properties` |
| `convert-transforms/src/manifest_trimmer.rs` | keeps only what spine, contents, guide or `src`/`href` name: an OPF-only cover is deleted | do not run it for newspapers |
| `split_chapters.rs` | splits files of 10 kB or more at a second `h1`/`h2`, fixing contents entries but not links inside pages | do not run it for newspapers |
| `merge_metadata.rs` | random book ID each run (Python derives it from the title) | plugin sets `uid` itself |
| `convert-input-pdf/src/pdftohtml.rs` | uses `-nomerge -p` and extracts images; Python uses `-i` without `-nomerge`, so text runs differ. **Text is unescaped and written into XHTML as is**: a synthetic PDF containing `&` and `<` converted with exit 0 into a malformed page. No subprocess timeout | own runner and reader; fix the escaping separately |
| `ebook-convert/src/main.rs` | **none of Calibre's options** | see below |

Internal links survive as written: the writer copies XHTML verbatim. Images pass through unchanged.

The CLI has only `-v --extra-css --max-image-size --jpeg-quality --debug-pipeline --pdf-engine --pdf-dpi
--dump-config` (and `convert --from/--to/-o`); anything else is a hard error. Local scripts use `--title
--authors --language --cover --preserve-cover-aspect-ratio --output-profile --level1-toc --level2-toc --chapter
--max-toc-links`, with HTML and OPF input, and Calibre-Web can add `--from-opf`. So the Rust tool cannot stand in
for `ebook-convert` generally, and this plan does not try to.

## Where the time goes (measured)
Three issues of 24–46 pages, `--model none`, on a busy 20-thread machine: parse 10–20 s, EPUB 24–30 s.
- Parse: extraction takes 7–15 s of it (mostly `pdftocairo` and the Python walk over its SVG, run in threads);
  `stream.py` 1.6–3.3 s; the rest, 3–6 s, is layout logic.
- EPUB: mostly `pdftoppm` in `epub.Renders.draw`, and mostly **PNG compression of a temporary file**: on 4 pages
  at 150 dpi, 2.5 s/page with `-png` against 0.22 s/page without (PPM). Both are lossless. This is a small change
  to make now, in Python, whatever is decided about Rust; the port should use PPM from the start.

## PDF extraction: library or poppler
The thresholds throughout `parse.py`, `lines.py` and `media.py`, and all seven profiles, are tuned to what
`pdftohtml` emits: how it cuts runs, its family names, its integer sizes at 1.5× points. Another extractor changes
all of that, so parity could no longer be checked and every profile would need retuning.

| Option | For | Against | Checked how |
|---|---|---|---|
| Keep poppler (recommended) | same input, so exact parity is possible | external binaries; XML and SVG parsing remain | in use now |
| `lopdf` (already a dependency) | objects and content streams | no text layout or rendering; reals are `f32` | 0.39 source |
| `pdfium-render` | text, path, image and form objects | PDFium shipped separately; not thread-safe | docs.rs 0.9.8 only |
| `hayro-interpret` | Rust; glyphs, paths, images, clips | `Device` trait shows no text-object or form boundaries, which grouping uses | docs.rs 0.10.0 trait page only; fonts and Unicode not checked |
| `mupdf` | mature engine | AGPL-3.0, this project is GPL-3.0 | crates.io 0.8.0 licence only |

Put extraction behind a trait (`pages -> runs, shapes, images, text objects`) so a library can be tried later
against the same parity tests.

## Module map
About 3,900 lines of Python; expect 6,000–7,000 of Rust plus tests. Sizes are estimates.
| Python (lines) | Rust | ~lines | Notes |
|---|---|---|---|
| `extract.py` (362) | `extract/poppler.rs`, `extract/svg.rs` | 700 | `quick-xml` for text; the SVG walk needs id lookup, so a DOM (`roxmltree`, not checked) |
| `pdfobj.py`, `stream.py` (146) | `extract/stream.rs` | 250 | on `lopdf`; compare positions, `f32` against Python floats |
| `geometry.py`, `profile.py` (123) | `geom.rs`, `profile.rs` | 250 | same TOML files, one copy |
| `lines.py`, `group.py` (524) | `lines.rs`, `group.rs` | 850 | |
| `media.py` (429) | `media.rs` | 700 | |
| `parse.py` (1,246) | `page/`, `faces.rs`, `issue.rs` | 2,000 | split it while porting |
| `jumps.py`, `briefs.py`, `notices.py` (496) | same names | 800 | |
| `tables.py`, `epub.py` (430) | `tables.rs`, `book.rs` | 750 | builds XHTML, images and the contents tree |
| `__main__.py`, `model.py` (128) | CLI flags; model hook later | 150 | |

New crates: `fancy-regex` (the patterns use look-ahead and look-behind, which `regex` lacks; both kinds are
documented, its differences from Python `re` are not), `unicode-normalization`, `indexmap`, maybe `roxmltree`.
The sidecar stays a separate build, so candle never enters this workspace.

**Traps that silently change results** (give each a test): `max` with `key` keeps the first of equals, Rust's
`max_by_key` the last; `round()` rounds halves to even; `Counter.most_common` and `mode` break ties by first seen
(use ordered maps); sorts must stay stable; objects compare by identity (use indices into an arena); lines are
edited in place between stages; slices count characters, not bytes; `str.isupper`/`isalpha` differ from `char`
methods. Python output was identical under two hash seeds on one issue, so exact comparison is reasonable.

CLI: `ebook-convert-rs issue.pdf book.epub --newspaper NAME [--ads include|exclude] [--pages 1,3]
[--newspaper-json FILE] [--title T]`; also accept `--authors`, `--language` and `--output-profile`.

## Proving parity
The contract is `TRUTH_FORMAT.md` and `tools/score.py`.

**Changes to make first** (Python side):
1. `score.py` gets `--parser-cmd`: run the binary with `--profile` and the same `--pages`, read its JSON, treat a
   non-zero exit as an empty parse. Its ground-truth words stay from Python's `pdftotext` call.
2. `to_json` lacks what `--links` needs: add `joined` and `tail_continues` per article (`jumps.followed` uses
   them). Add `printed` per page (for `check.py`) and a `stats` object (`model`, `model_calls`). Document them.
3. A `--dump-extract` in both parsers: runs, shapes, images, text objects per page.
4. A diff tool that compares two outputs over every issue, and reports **counts only** for held-out pages.

**Three gates, in order:** (1) extraction dumps equal on every page of every issue; (2) JSON equal: same block
types, text, article grouping and links, boxes within 0.1 pt; (3) `score.py` gives the same figure for every
metric on both splits, and the same `--links` total. Every remaining difference is explained or fixed.

For the book, compare the unzipped contents, not bytes: contents tree, reading order, each article's text, link
targets, image count and pixel sizes. Image bytes will differ (another JPEG encoder and resize filter, not
compared yet). Then `epubcheck` and reading on the devices.

**Book size: not handled in this port (open decision).** Large issues can pass the attachment limit of mail-to-device
services (often 25 MB). If that matters, add an optional setting and choose then between splitting the issue and
shrinking pictures.

Port the 71 synthetic tests with the code they cover; they are the best statement of intent. CI already installs
poppler. Fixtures stay synthetic.

## A safe way into Calibre-Web
Found in the container: **no `pdftocairo` anywhere** (Calibre bundles only `pdfinfo`, `pdftohtml`, `pdftoppm`,
`pdftotext`); ingest and library conversion call `ebook-convert` by name; the web UI calls a stored full path;
`/usr/local/bin` precedes `/usr/bin`. The image follows `latest`.

- **Filing rule for either step.** Calibre-Web shows each publication as one series, stacked. Add the EPUB as a
  second format of the book the PDF already has, keeping its title, series and series index (the index carries the
  issue date). Never make a second book or title for the same publication, and never add a second import path.
- **Step A, no change to Calibre-Web.** A host job converts newspaper PDFs and imports the EPUB with `calibredb`,
  as local scripts already do for other books. Rollback: stop the job. This can also be the permanent answer.
- **Step B, dispatcher.** A short shell script named `ebook-convert`, mounted read-only into `/usr/local/bin`:
  - use Rust only if the input is a `.pdf` whose name matches a rule (pattern → profile, kept outside the
    repository), and no `disabled` flag file exists; otherwise `exec /app/calibre/ebook-convert "$@"`;
  - convert to a temporary file with a timeout; accept it only if the exit is 0, the zip opens and the article
    count is above the rule's minimum; then rename into place;
  - on failure, log, alert, and run stock Calibre.
  It needs the binary and poppler inside the container: a derived image adding `poppler-utils`, rebuilt on every
  update. The compose file is root-owned, so you apply this step with `sudo`. Rollback: `touch disabled`
  (immediate), or remove the mounts and recreate the container. The web UI path is left pointing at stock.

Host and container are both Ubuntu 24.04 (glibc 2.39), so one build should run in both; try it in Phase 5.

## Phases
Effort is agent run time, a rough guess, excluding your review and reading tests.

| Phase | Work | Exit test | Run time |
|---|---|---|---|
| 0. Freeze and harness | commit `newspaper/` (untracked today), tag the Python reference; PPM change; the four parity changes; save reference outputs outside the repo | scorer unchanged via `--parser-cmd` pointed at the Python parser | 1 h |
| 1. Extraction | crate, profile loading, poppler runners, SVG walk, content stream | gate 1; all profile patterns compile | 2–3 h |
| 2. Lines and grouping | `geom`, `lines`, `group` | their ported tests; line and frame dumps equal | 1–2 h |
| 3. Page and issue | `media`, `briefs`, `notices`, `parse`, `jumps`, JSON | gates 2 and 3 | 3–6 h |
| 4. Book | plugin, EPUB writer fixes, images, tables, CLI flags | book comparison, `epubcheck`; you read two issues | 2–3 h |
| 5. Shadow and Step A | daily job runs both, compares, imports the Python book | 14 days without an unexplained difference or crash | 1 h + 2 weeks |
| 6. Step B | dispatcher, image, rollback drill | non-newspaper inputs give the same result as before; rollback tried | 1–2 h |
| 7. Retire Python parser | tools read Rust dumps; update skill and docs | profile skill works end to end on one paper | 1–2 h |

About 12–20 hours in all, with Phase 3 the least certain. One reviewable change per phase (Phase 3 in two or
three), following the repository rules: `thiserror`, documented public API, tests in the module, fmt and clippy.

## What stays in Python
`score.py`, `check.py`, `draft.py`, `census.py`, `viz.py`, `select_pages.py`, `draw_truth.py` and the
`newspaper-profile` skill: they are development tools, and `viz.py --json` already draws any parser's output.
`census.py`, `draft.py` and `check.py` read `extract.py` directly; until Phase 7 they keep doing so (gate 1 makes
that safe), then read `--dump-extract`. `haiku_baseline.py` uses parser internals: retire it with the parser.
Profiles stay where they are, read by both. Between Phase 0 and 7 a parser fix must land in both, so keep that
window short.

## Risks
- **Parity takes longer than the port.** Small ordering or rounding differences cascade into grouping. The staged
  dumps are there to localise them.
- **The Python keeps changing** during the port. Freeze it, or every change is made twice.
- **Poppler updates** (host or image) move extraction under both parsers. Record the version with the scores and
  run `check.py` against baselines after upgrades.
- **Faithful port keeps the current limits** (README "Limits"), and a daily unattended run can produce a poor book
  without failing. Keep a health check after each run, not only an exit code.
- **Untrusted PDFs:** keep timeouts, private temporary folders, and no DTD or entity expansion.
- **Public repository:** dumps, reference outputs and diffs are newspaper content and stay out of it.

## Decisions for you
1. Go at all? It buys one tool, not speed. Taking only the PPM change is a valid outcome.
2. Poppler kept as an external dependency (recommended), or a library now with retuning.
3. Stop at Step A, or also do Step B and own a derived Calibre-Web image.
4. On a failed newspaper conversion: stock Calibre's poor book plus an alert (proposed), or no book and an alert.
5. Models: leave them out of Rust (recommended), or call the existing sidecar later.
6. Freeze the Python parser at Phase 0, and delete it after Phase 7?
7. EPUB 3 support for every conversion, or only the newspaper path (recommended first).
