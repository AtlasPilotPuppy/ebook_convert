# Answer keys and parser output

## Answer key: one file per page
`$NEWS_DATA/truth/<tune|holdout>/<page name>.json` (page names and splits are in `$NEWS_DATA/pages.json`).
Boxes are `[x1, y1, x2, y2]` in pixels of the page render in `$NEWS_DATA/renders/` (100 dpi, media box).
Read them from the printed page alone, never from parser output.

```json
{"name": "paper-2026-01-02-p3", "page": 3,
 "stories": [{"id": "s1", "headline": "first few words", "headline_box": [0,0,0,0], "deck_box": null,
              "byline_box": null, "columns": [[0,0,0,0]], "continues_to": null, "continued_from": null}],
 "photos": [{"box": [0,0,0,0], "story": "s1", "caption_box": [0,0,0,0], "credit_box": null}],
 "ads": [[0,0,0,0]],
 "tables": [[0,0,0,0]]}
```

- `columns`: the story's running text only, one box per column piece, **in reading order** (left to right, each
  top to bottom). Headline, deck, byline, caption and "continued" lines are outside these boxes.
- `continues_to` / `continued_from`: the page label as printed ("A4", "11", "next"), else null. A short item that
  only points elsewhere at its end ("→P4", "Page 6") has `continues_to`.
- A pure index line or teaser box that only advertises another page is not a story.
- `photos`: every editorial photograph or illustration. `story` is null if it belongs to none.
- `ads`: each advertisement, one box around all of it.
- `tables`: stock tables, listings, puzzles, charts and other graphics that are not story text.

## Parser output
JSON with boxes in PDF points from the top-left of the media box (answer-key pixels × 0.72).

```json
{"pages": [{"page": 3, "printed": "A3", "blocks": [{"type": "body", "box": [0,0,0,0], "text": "...", "article": "a1"}]}],
 "articles": [{"id": "a1", "section": "", "headline": "", "deck": [], "byline": "", "paragraphs": [],
               "images": [{"box": [0,0,0,0], "caption": "", "credit": "", "after_paragraph": 0}],
               "continues_to": null, "continued_from": null, "joined": false, "tail_continues": null,
               "linked_article": null}],
 "stats": {"model": "none", "model_calls": 0}}
```

Block types: `headline, deck, byline, body, caption, credit, photo, ad, table, jump_out, jump_in, section, other`.
Body blocks of one article appear in reading order.

`printed` is the page label read off that page itself, or null. `joined`: a continuation was appended to the article;
`tail_continues` is then the pointer at the end of the appended part, or null. `stats` names the model tier that ran
and how often it was asked.
