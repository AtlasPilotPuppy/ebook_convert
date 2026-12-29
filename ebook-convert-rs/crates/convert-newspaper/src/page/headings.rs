//! Headlines with their decks and bylines, told from subheadings and pull quotes.

use std::sync::LazyLock;

use super::kinds::{is_head, is_jump_head, neighbours, DATELINE};
use crate::extract::Rect;
use crate::geom;
use crate::group::{stops, Byline, Heading};
use crate::lines::{stack, text_of, Line};
use crate::media::stem;
use crate::profile::Profile;
use crate::py;

static FROM_FRONT: LazyLock<crate::pattern::Pattern> = LazyLock::new(|| {
    crate::pattern::Pattern::new(
        r"(?i)^[\W_]*from (?:page (?:one|1|a1)|the front(?: page)?)[\W_]*$",
    )
    .expect("a constant pattern compiles")
});

/// The banner over the continuations of front-page stories.
pub(super) fn is_from_front(line: &Line, profile: &Profile) -> bool {
    FROM_FRONT.is_match(&line.text) && line.size as f64 > profile.body_sizes.1
}

/// Is one of the "continued from" lines `starts` under the box, within `reach`?
pub(super) fn under_it(lines: &[Line], rect: Rect, starts: &[usize], reach: f64) -> bool {
    starts.iter().any(|&j| {
        let j = &lines[j];
        let gap = j.y - rect[3];
        -0.25 * (rect[3] - rect[1]) <= gap && gap <= reach && geom::x_overlap(j.rect(), rect) > 0.0
    })
}

/// Is this high line the headline of a story carried over from another page, rather than the running head?
/// `starts`: the "continued from" lines.
pub(super) fn carried_over(lines: &[Line], at: usize, profile: &Profile, starts: &[usize]) -> bool {
    let line = &lines[at];
    if profile.sections_whole.is_match(&line.text) {
        return false;
    }
    (is_head(line, profile) && line.size as f64 >= 1.5 * profile.head_min)
        || (line.size as f64 >= profile.head_min && under_it(lines, line.rect(), starts, line.h()))
}

/// Does the column to the left of the box break off mid-sentence, below its top? Then the sentence carries on
/// under the box, and the box is a subheading at the head of a column, not the headline of a new story.
fn runs_into(lines: &[Line], rect: Rect, body: &[usize], colw: f64) -> bool {
    let left = body.iter().map(|&i| &lines[i]).filter(|b| {
        let across = rect[0] - b.x;
        0.6 * colw < across && across < 1.4 * colw && b.y > rect[1]
    });
    py::first_max(left, |a, b| py::order(a.y, b.y)).is_some_and(|lowest| !stops(&lowest.text))
}

/// Is this short piece of display type shut in by a short rule above and another below?
fn framed(rect: Rect, hrules: &[Rect], colw: f64) -> bool {
    let cx = (rect[0] + rect[2]) / 2.0;
    let rule = |lo: f64, hi: f64| {
        hrules.iter().any(|h| {
            lo <= h[1]
                && h[1] <= hi
                && h[0] - 4.0 <= cx
                && cx <= h[2] + 4.0
                && h[2] - h[0] <= 1.15 * colw
        })
    };
    rect[2] - rect[0] <= colw
        && rule(rect[1] - 30.0, rect[1] + 3.0)
        && rule(rect[3] - 3.0, rect[3] + 30.0)
}

/// What the headlines of a page are read from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Around<'a> {
    pub lines: &'a [Line],
    pub body: &'a [usize],
    pub bylines: &'a [Byline],
    pub profile: &'a Profile,
    pub colw: f64,
    pub page_num: i64,
    pub width: f64,
    pub height: f64,
    pub hrules: &'a [Rect],
    pub starts: &'a [usize],
}

impl Around<'_> {
    /// The blocks of headline lines that can be headlines.
    fn candidates(&self, head_lines: &[usize]) -> Vec<Heading> {
        let (lines, profile) = (self.lines, self.profile);
        let blocks = stack(lines, head_lines, 0.7, |a, b| {
            a.size.abs_diff(b.size) <= 2 && stem(&a.fam) == stem(&b.fam)
        });
        let mut out = Vec::new();
        for block in blocks {
            let Some(mut rect) = geom::union(block.iter().map(|&i| lines[i].rect())) else {
                continue;
            };
            let text = text_of(lines, &block);
            let size = block
                .iter()
                .map(|&i| lines[i].size)
                .max()
                .unwrap_or_default();
            let tall = rect[3] - rect[1];
            let pointer = self
                .starts
                .iter()
                .copied()
                .find(|&j| under_it(lines, rect, &[j], 1.5 * tall));
            let letters = text.chars().filter(|&c| py::is_alnum(c)).count();
            let banner = self.page_num == 1
                && block.len() == 1
                && rect[1] < 0.1 * self.height
                && rect[2] - rect[0] > 0.55 * self.width
                && size as f64 > 3.0 * profile.head_min;
            if letters < if pointer.is_some() { 1 } else { 3 }
                || profile.sections_whole.is_match(&text)
                || profile.skip_head.is_match(&text)
                || banner
            {
                continue;
            }
            // a jump head is often one short word: it heads the whole column its pointer opens
            if let Some(pointer) = pointer {
                rect[2] = py::max(py::max(rect[2], lines[pointer].x2), rect[0] + self.colw);
            }
            out.push(Heading {
                lines: block,
                rect,
                text,
                size,
                decks: Vec::new(),
                bylines: Vec::new(),
                end: rect[3],
                opens: false,
            });
        }
        out.sort_by(|a, b| {
            py::order(a.rect[1], b.rect[1]).then_with(|| py::order(a.rect[0], b.rect[0]))
        });
        out
    }

    fn signed(&self, h: &Heading) -> bool {
        self.bylines.iter().any(|b| {
            let gap = b.rect[1] - h.rect[3];
            (b.rect[0] - h.rect[0]).abs() < 0.5 * self.colw && (-3.0..90.0).contains(&gap)
        })
    }

    /// Is a smaller heading `h` the deck of the headline `m` over it?
    fn deck_of(
        &self,
        h: &Heading,
        m: &Heading,
        signed: bool,
        set_as_deck: bool,
        boxed: bool,
    ) -> bool {
        let colw = self.colw;
        let axes = (h.rect[0] + h.rect[2] - m.rect[0] - m.rect[2]).abs();
        // a headline set ragged is narrower than its column, and a centred deck may stick out on both sides
        let within = h.rect[0] >= m.rect[0] - 15.0
            && h.rect[2] <= py::max(m.rect[2], m.rect[0] + colw) + 15.0;
        let centred = axes < 0.24 * colw && h.rect[2] - h.rect[0] <= 1.1 * (m.rect[2] - m.rect[0]);
        let gap = h.rect[1] - m.end;
        if !((-5.0..=90.0).contains(&gap) && (within || centred)) {
            return false;
        }
        let aligned = (h.rect[0] - m.rect[0]).abs() < 0.12 * colw || axes < 0.24 * colw;
        let (size, over) = (h.size as f64, m.size as f64);
        // a smaller heading under a headline is its deck, unless it has a byline of its own and reads as a headline
        // directly under it on the same axis, a headline that would leave the one above with no story is its deck
        let bare = size <= 0.75 * over && aligned && h.rect[1] - m.end <= 30.0;
        // a small label between two rules under a headline (a score, a place) is its kicker
        bare || (boxed && size <= 0.65 * over && h.rect[1] - m.end <= 40.0)
            || (set_as_deck && h.size < m.size)
            || (size <= 0.65 * over && aligned)
            || (size <= 0.8 * over && !signed)
    }

    /// The headlines (with their decks and bylines) and the lines that turned out to be subheadings.
    pub(super) fn make_headings(
        &self,
        head_lines: &[usize],
        deck_lines: &[usize],
    ) -> (Vec<Heading>, Vec<usize>) {
        let (lines, profile, colw) = (self.lines, self.profile, self.colw);
        let mut mains: Vec<Heading> = Vec::new();
        let mut subs = Vec::new();
        let mut smaller: Vec<(Heading, bool)> = Vec::new();
        for mut h in self.candidates(head_lines) {
            // small and often mid-column, but it opens a part of its own
            if h.lines.iter().all(|&i| is_jump_head(&lines[i], profile)) {
                h.opens = true;
                mains.push(h);
                continue;
            }
            let narrow = h.rect[2] - h.rect[0] <= 1.3 * colw;
            let signed = self.signed(&h);
            let (Some(&first), Some(&last)) = (h.lines.first(), h.lines.last()) else {
                continue;
            };
            let (up, _) = neighbours(lines, first, self.body, colw, self.hrules);
            let (_, down) = neighbours(lines, last, self.body, colw, self.hrules);
            let opens = down.is_some_and(|d| DATELINE.is_match(&lines[d].text));
            if narrow
                && !signed
                && !opens
                && h.size as f64 <= 1.5 * profile.body_sizes.1
                && down.is_some()
                && (up.is_some() || runs_into(lines, h.rect, self.body, colw))
            {
                // a small heading with story text on both sides, or a sentence running round it
                subs.extend(&h.lines);
                continue;
            }
            // display type, or type over a "continued from" line, is a headline whatever the columns beside it do
            let tall = h.rect[3] - h.rect[1];
            let quiet = (h.size as f64) < 2.0 * profile.head_min
                && !under_it(lines, h.rect, self.starts, 1.5 * tall);
            if narrow && quiet && !signed {
                if let (Some(up), Some(down)) = (up, down) {
                    let (up, down) = (&lines[up].text, &lines[down].text);
                    if !stops(up) && (up.ends_with('-') || py::starts_lower(down)) {
                        continue; // a sentence runs straight past it: a pull quote
                    }
                }
            }
            smaller.push((h, signed));
        }
        for (h, signed) in smaller {
            let set_as_deck = h
                .lines
                .iter()
                .any(|&i| profile.is_deck_face(&lines[i].fam, lines[i].size));
            let boxed = framed(h.rect, self.hrules, colw);
            let mut upward: Vec<usize> = (0..mains.len()).collect();
            upward.sort_by(|&a, &b| py::order(-mains[a].rect[3], -mains[b].rect[3]));
            let parent = upward
                .into_iter()
                .find(|&m| self.deck_of(&h, &mains[m], signed, set_as_deck, boxed));
            match parent {
                Some(m) => {
                    let parent = &mut mains[m];
                    parent.end = py::max(parent.end, h.rect[3]);
                    parent.decks.push(h.lines);
                }
                None => mains.push(h),
            }
        }
        self.add_decks(&mut mains, deck_lines);
        self.add_bylines(&mut mains);
        (mains, subs)
    }

    fn add_decks(&self, mains: &mut [Heading], deck_lines: &[usize]) {
        let lines = self.lines;
        let mut decks = stack(lines, deck_lines, 0.9, |a, b| {
            a.fam == b.fam && a.size.abs_diff(b.size) <= 1
        });
        decks.sort_by(|a, b| py::order(lines[a[0]].y, lines[b[0]].y));
        for deck in decks {
            let Some(rect) = geom::union(deck.iter().map(|&i| lines[i].rect())) else {
                continue;
            };
            let cx = (rect[0] + rect[2]) / 2.0;
            let size = lines[deck[0]].size;
            let above = mains.iter_mut().filter(|m| {
                let gap = rect[1] - m.end;
                m.rect[0] - 15.0 <= cx
                    && cx <= m.rect[2] + 15.0
                    && (-5.0..=110.0).contains(&gap)
                    && size < m.size
            });
            if let Some(parent) = py::first_max(above, |a, b| py::order(a.rect[3], b.rect[3])) {
                parent.end = py::max(parent.end, rect[3]);
                parent.decks.push(deck);
            }
        }
    }

    fn add_bylines(&self, mains: &mut [Heading]) {
        let mut down: Vec<&Byline> = self.bylines.iter().collect();
        down.sort_by(|a, b| py::order(a.rect[1], b.rect[1]));
        for byline in down {
            let cx = (byline.rect[0] + byline.rect[2]) / 2.0;
            let above = mains.iter_mut().filter(|m| {
                let gap = byline.rect[1] - m.end;
                m.rect[0] - 15.0 <= cx && cx <= m.rect[2] + 15.0 && (-5.0..=130.0).contains(&gap)
            });
            if let Some(parent) = py::first_max(above, |a, b| py::order(a.rect[3], b.rect[3])) {
                parent.end = py::max(parent.end, byline.rect[3]);
                parent.bylines.push(byline.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn set(x: f64, y: f64, text: &str, w: f64, size: i64, family: &str) -> Run {
        let mut r = run(x, y, text, w);
        (r.fam, r.size, r.h) = (family.into(), size, size as f64 + 2.0);
        r
    }

    fn built(runs: &[Run]) -> Vec<Line> {
        build(runs, &profile(), 170.0, &[])
    }

    #[test]
    fn display_type_high_on_a_page_is_a_headline() {
        let prof = profile();
        let big = built(&[set(0.0, 40.0, "HARBOR", 110.0, 36, "Head")]);
        assert!(carried_over(&big, 0, &prof, &[]));
        let small = built(&[
            set(0.0, 40.0, "HARBOR", 110.0, 22, "Other"),
            run(0.0, 66.0, "from Page A1", 90.0),
        ]);
        assert!(!carried_over(&small, 0, &prof, &[]));
        assert!(carried_over(&small, 0, &prof, &[1]));
    }

    #[test]
    fn a_sentence_running_round_a_column_top_makes_a_subheading() {
        let left = built(&[
            run(0.0, 100.0, "and so the story goes on without", 170.0),
            run(0.0, 400.0, "an end to the sentence that", 170.0),
        ]);
        let rect = [190.0, 100.0, 300.0, 116.0];
        assert!(runs_into(&left, rect, &[0, 1], 170.0));
        let done = built(&[run(0.0, 400.0, "it ends here.", 170.0)]);
        assert!(!runs_into(&done, rect, &[0], 170.0));
    }

    #[test]
    fn a_score_between_rules_is_a_kicker_not_a_new_story() {
        let lines = built(&[
            set(0.0, 40.0, "THE MATCH REPORT HEADLINE", 300.0, 45, "Head"),
            set(40.0, 120.0, "HOME 3, AWAY 1", 90.0, 21, "Head"),
        ]);
        let bylines = [Byline {
            lines: Vec::new(),
            rect: [40.0, 170.0, 130.0, 186.0],
            text: "By Pat Doe".into(),
        }];
        let rules = [[45.0, 112.0, 125.0, 113.0], [45.0, 150.0, 125.0, 151.0]];
        let prof = profile();
        let around = Around {
            lines: &lines,
            body: &[],
            bylines: &bylines,
            profile: &prof,
            colw: 170.0,
            page_num: 2,
            width: 1200.0,
            height: 2300.0,
            hrules: &rules,
            starts: &[],
        };
        let (mains, _) = around.make_headings(&[0, 1], &[]);
        assert_eq!((mains.len(), mains[0].decks.len()), (1, 1));
    }

    #[test]
    fn a_jump_keyword_opens_a_part_and_the_columns_run_on_under_it() {
        let prof = Profile::parse(
            "body = '^Text$'\nbody_sizes = [14, 14]\nhead = '^Head$'\nhead_min = 20\n\
             jump_heads = [['^Key$', 16, 16]]\n",
            "test",
        )
        .unwrap();
        let column = |x: f64, top: f64, rows: u32, order: usize| {
            (0..rows).map(move |i| {
                let y = top + 16.0 * f64::from(i);
                let mut r = run(x, y, &format!("words of line {i} run on and"), 170.0);
                r.order = order + i as usize;
                r
            })
        };
        let mut runs: Vec<Run> = column(0.0, 100.0, 20, 0)
            .chain(column(190.0, 100.0, 5, 100))
            .chain(column(190.0, 220.0, 12, 200))
            .chain(column(380.0, 100.0, 20, 300))
            .collect();
        for (at, (x, y, text)) in [(0.0, 80.0, "FIRST PART"), (190.0, 195.0, "SECOND PART")]
            .into_iter()
            .enumerate()
        {
            let mut r = set(x, y, text, 90.0, 16, "Key");
            r.order = 1000 + at;
            runs.push(r);
        }
        let lines = build(&runs, &prof, 170.0, &[]);
        let (keys, body): (Vec<usize>, Vec<usize>) =
            (0..lines.len()).partition(|&i| lines[i].fam == "Key");
        let around = Around {
            lines: &lines,
            body: &body,
            bylines: &[],
            profile: &prof,
            colw: 170.0,
            page_num: 2,
            width: 1200.0,
            height: 2300.0,
            hrules: &[],
            starts: &[],
        };
        let (heads, _) = around.make_headings(&keys, &[]);
        let stories = crate::group::group(&lines, &heads, &body, 170.0, &[], &[]);
        let found: std::collections::BTreeMap<&str, BTreeSet<i64>> = stories
            .iter()
            .map(|s| {
                let name = s.head.map_or("", |h| heads[h].text.as_str());
                let lefts = s.frames.iter().map(|f| f.x.round() as i64).collect();
                (name, lefts)
            })
            .collect();
        assert_eq!(found["FIRST PART"], BTreeSet::from([0, 190]));
        assert_eq!(found["SECOND PART"], BTreeSet::from([190, 380]));
    }
}
