# Profile fields

A TOML file. Patterns are Python regular expressions used with `re.search` on a font **family name** or on the text
of **one printed line**. Sizes are the numbers `tools/census.py` prints (not points). Anchor family patterns
(`^Name$`) when one face is meant, or they catch its relatives. Use single-quoted TOML strings so backslashes
survive. A field left out takes the default in `newsparse/profile.py`.

A face list is `[[pattern, smallest, largest], ...]`.

## The four that matter most

| Field | Holds | Symptom when wrong |
|---|---|---|
| `body` | families of running story text, with italic, bold and semibold variants | stories lose paragraphs, end mid-sentence; long text "in no story" |
| `body_sizes` | `[smallest, largest]` of story text | same; too wide lets listings and ads into stories |
| `head` | all families used for story headlines, on every section | stories with no headline, or two stories glued under one |
| `head_min` | smallest headline size, above `body_sizes` | too high: short items lose titles. Too low: subheads split stories |

## Pointers between pages

| Field | Holds |
|---|---|
| `jump_out` | the "continued on page N" line, **one capture group** for the label (make other groups `(?:...)`) |
| `jump_in` | the "continued from page N" line, one capture group |
| `jump_heads` | face list for the small capital title that opens each part on a page of continuations |

The defaults cover common English wordings; set these only when the paper words or draws it differently (arrows,
"See X, A4"). Symptom: pointers not followed, stories that stop mid-sentence with the rest elsewhere.

## Page furniture

| Field | Holds |
|---|---|
| `sections` | section names printed at the tops of pages |
| `section_codes` | a table for papers that print only a code there, e.g. `[section_codes]` then `B = 'BUSINESS'` (at the end of the file) |
| `drop` | families used only for listings, market tables, symbols, barcodes and watermarks |
| `skip_head` | titles of recurring features that are not stories (puzzles, horoscopes); never a news headline |
| `teaser` | text of boxes that only advertise a page inside |
| `pullquote` | families used only for pull quotes; if that face also sets headlines, leave it out |
| `brief_ref` | the page label closing each item of a news digest; the default covers "A4", "Page B2", "P6" |

## Bylines, decks, captions

| Field | Holds | Symptom when wrong |
|---|---|---|
| `byline` | what a byline's text looks like, when not simply "By ..." | authors read as text, or a byline cuts a column from its headline |
| `byline_faces` | face list reserved for bylines | same |
| `deck_faces` | face list of sub-headlines under a headline | decks become separate headlines |
| `caption_faces` | face list of photo captions | captions read as story text; photos without captions |
| `caption_credit` | **one** face `[pattern, smallest, largest]` for photo credits | credits in text; editorial photos taken for ads |

## Finding values
In the census: the face with the largest share of text is almost always `body`; "LINES DIRECTLY UNDER PICTURES"
shows captions and credits; "LINES THAT MAY BE CONTINUATION NOTES" shows the jump wording; families appearing at
large sizes on many pages are `head`. Check a suspicious family on the page itself with `tools/viz.py` before
listing it: advertisements bring their own faces.

## Side effects worth knowing
- A family listed in `head` is no longer read as a section banner. If one face sets both banner headlines and
  section names, choose which to lose and say so.
- Listing one cut in `byline_faces` makes its whole family count as the paper's own type, which changes what is
  taken for an advertisement.
- Lines in a `drop` face are not discarded: listings and tables appear in the book as pictures. Most papers need
  this field, and a drafted profile often lacks it.
