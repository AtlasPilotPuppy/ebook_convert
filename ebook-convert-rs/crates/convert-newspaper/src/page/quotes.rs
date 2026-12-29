//! Callouts repeat a sentence of the story in display type. Neither line of one is a headline, and the story's
//! columns run through.

use std::collections::HashSet;

use super::kinds::BY;
use crate::extract::{Rect, Shape};
use crate::geom;
use crate::group::stops;
use crate::lines::{stack, text_of, Line};
use crate::profile::Profile;
use crate::py;

/// Short thick bars, no wider than a column: too thick to be ruled lines.
pub(super) fn heavy_bars(shapes: &[Shape], colw: f64) -> Vec<Rect> {
    shapes
        .iter()
        .filter(|s| {
            let r = s.rect;
            let (width, thick) = (r[2] - r[0], r[3] - r[1]);
            !s.stroke && (4.0..=14.0).contains(&thick) && 60.0 <= width && width <= 1.15 * colw
        })
        .map(|s| s.rect)
        .collect()
}

fn opens_quote(text: &str) -> bool {
    text.starts_with(['“', '"', '‘'])
}

fn closes_quote(text: &str) -> bool {
    text.ends_with(['”', '"', '’'])
}

/// The large lines named that are at most `widest` wide, in blocks of one face.
fn large(
    lines: &[Line],
    named: &[usize],
    profile: &Profile,
    widest: f64,
) -> (Vec<usize>, Vec<Vec<usize>>) {
    let big: Vec<usize> = named
        .iter()
        .copied()
        .filter(|&i| {
            let l = &lines[i];
            l.size as f64 > profile.body_sizes.1 && l.w() <= widest
        })
        .collect();
    let blocks = stack(lines, &big, 0.8, |a, b| {
        a.fam == b.fam && a.size.abs_diff(b.size) <= 1
    });
    (big, blocks)
}

fn words_and_bounds(lines: &[Line], block: &[usize]) -> Option<(String, Rect)> {
    let rect = geom::union(block.iter().map(|&i| lines[i].rect()))?;
    Some((py::strip(&text_of(lines, block)).to_owned(), rect))
}

/// Callouts between a pair of rules, and callouts signed with no rules: the lines of each, and the rules that
/// frame them.
pub(super) fn pull_quotes(
    lines: &[Line],
    named: &[usize],
    hrules: &[Rect],
    colw: f64,
    profile: &Profile,
    bars: &[Rect],
) -> (Vec<Vec<usize>>, Vec<Rect>) {
    let (big, blocks) = large(lines, named, profile, 1.2 * colw);
    let body_high = profile.body_sizes.1;
    let mut found: Vec<Vec<usize>> = Vec::new();
    let mut used = Vec::new();
    for block in blocks {
        let Some((text, rect)) = words_and_bounds(lines, &block) else {
            continue;
        };
        let cx = (rect[0] + rect[2]) / 2.0;
        let centred = |h: &Rect| ((h[0] + h[2]) / 2.0 - cx).abs() <= 0.2 * colw;
        let framing = |lo: f64, hi: f64| {
            hrules.iter().copied().filter(move |h| {
                lo <= h[1] && h[1] <= hi && centred(h) && h[2] - h[0] <= 1.15 * colw
            })
        };
        let lower = |a: &Rect, b: &Rect| py::order(a[1], b[1]);
        let above = py::first_max(framing(rect[1] - 55.0, rect[1] + 3.0), lower);
        // a sentence or more, set large between a rule and a heavy bar under it, is a callout however long the rules
        let bar = py::first_min(
            bars.iter()
                .copied()
                .filter(|b| rect[3] - 3.0 <= b[1] && b[1] <= rect[3] + 30.0 && centred(b)),
            lower,
        );
        let barred = above.is_some()
            && bar.is_some()
            && block.len() >= 2
            && text.ends_with(['.', '!', '?', '”', '"', '’']);
        let below = if barred {
            bar
        } else {
            py::first_min(framing(rect[3] - 3.0, rect[3] + 100.0), lower)
        };
        let (Some(above), Some(below)) = (above, below) else {
            continue;
        };
        let short = py::max(above[2] - above[0], below[2] - below[0]) <= 0.75 * colw;
        let quoted = opens_quote(&text) && closes_quote(&text);
        let first = &lines[block[0]];
        // under a headline, the same frame holds a deck
        let titled = big.iter().any(|&i| {
            let l = &lines[i];
            let gap = above[1] - l.y2;
            l.size > first.size
                && !block.contains(&i)
                && geom::x_overlap(l.rect(), rect) > 0.0
                && (-5.0..=40.0).contains(&gap)
        });
        // over a smaller line on the same axis, past the rule, it is that story's headline and the line its deck
        let decked = big.iter().any(|&i| {
            let l = &lines[i];
            let gap = l.y - below[1];
            body_high < l.size as f64
                && l.size < first.size
                && (l.cx() - cx).abs() <= 0.1 * colw
                && (-3.0..=30.0).contains(&gap)
        });
        if !barred && !quoted && (!short || titled || decked) {
            continue;
        }
        let left = py::min(py::min(above[0], below[0]), rect[0]) - 6.0;
        let right = py::max(py::max(above[2], below[2]), rect[2]) + 6.0;
        found.push(
            named
                .iter()
                .copied()
                .filter(|&i| {
                    let l = &lines[i];
                    let middle = (l.y + l.y2) / 2.0;
                    left <= l.cx()
                        && l.cx() <= right
                        && above[1] - 2.0 <= middle
                        && middle <= below[1]
                })
                .collect(),
        );
        used.push(above);
        if !barred {
            used.push(below);
        }
    }
    let signed = signed_quotes(lines, named, &found, colw, profile);
    found.extend(signed);
    (found, used)
}

/// Callouts with no rules: a passage wholly in quotation marks, set large, with the speaker named under it on the
/// same axis.
fn signed_quotes(
    lines: &[Line],
    named: &[usize],
    known: &[Vec<usize>],
    colw: f64,
    profile: &Profile,
) -> Vec<Vec<usize>> {
    let taken: HashSet<usize> = known.iter().flatten().copied().collect();
    let free: Vec<usize> = named
        .iter()
        .copied()
        .filter(|i| !taken.contains(i))
        .collect();
    let (_, blocks) = large(lines, &free, profile, 2.3 * colw);
    let mut found = Vec::new();
    for mut block in blocks {
        let Some((text, rect)) = words_and_bounds(lines, &block) else {
            continue;
        };
        if block.len() < 2 || !opens_quote(&text) || !closes_quote(&text) {
            continue;
        }
        let (width, cx) = (rect[2] - rect[0], (rect[0] + rect[2]) / 2.0);
        let size = lines[block[0]].size;
        let name = free.iter().copied().find(|&i| {
            let l = &lines[i];
            let gap = l.y - rect[3];
            l.size < size
                && (-3.0..=45.0).contains(&gap)
                && (l.cx() - cx).abs() <= 0.08 * width
                && l.w() <= 0.6 * width
                && !BY.is_match(&l.text)
                && !stops(&l.text)
        });
        if let Some(name) = name {
            block.push(name);
            found.push(block);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn set(x: f64, y: f64, text: &str, w: f64, size: i64, family: &str) -> Run {
        let mut r = run(x, y, text, w);
        (r.fam, r.size, r.h) = (family.into(), size, size as f64 + 2.0);
        r
    }

    fn built(runs: &[Run]) -> (Vec<Line>, Vec<usize>) {
        let lines = build(runs, &profile(), 170.0, &[]);
        let named = (0..lines.len()).collect();
        (lines, named)
    }

    fn rule(y: f64) -> Rect {
        [70.0, y, 150.0, y + 1.0]
    }

    #[test]
    fn type_framed_by_short_rules_is_a_pull_quote() {
        let (lines, named) = built(&[
            set(60.0, 200.0, "We never saw", 100.0, 18, "Display"),
            set(60.0, 224.0, "it coming", 100.0, 18, "Display"),
        ]);
        let rules = [rule(185.0), rule(265.0)];
        let (found, used) = pull_quotes(&lines, &named, &rules, 170.0, &profile(), &[]);
        assert_eq!((found.len(), found[0].len(), used.len()), (1, 2, 2));
        let none = pull_quotes(&lines, &named, &[], 170.0, &profile(), &[]);
        assert!(none.0.is_empty() && none.1.is_empty());
    }

    #[test]
    fn a_callout_over_a_heavy_bar_is_not_a_headline() {
        let (lines, named) = built(&[
            set(0.0, 100.0, "Nobody expected the old", 170.0, 20, "Text"),
            set(0.0, 122.0, "pump to run again.", 170.0, 20, "Text"),
        ]);
        let above = [0.0, 92.0, 170.0, 92.5];
        let bar = [0.0, 150.0, 170.0, 156.0];
        let found = pull_quotes(&lines, &named, &[above], 170.0, &profile(), &[bar]).0;
        assert_eq!(found, [vec![0, 1]]);
        assert!(
            pull_quotes(&lines, &named, &[above], 170.0, &profile(), &[])
                .0
                .is_empty()
        );
    }

    #[test]
    fn a_signed_quotation_is_a_pull_quote() {
        let (lines, named) = built(&[
            set(20.0, 100.0, "\u{201c}We never saw", 300.0, 23, "Display"),
            set(40.0, 126.0, "it coming.\u{201d}", 260.0, 23, "Display"),
            set(145.0, 160.0, "Pat Doe", 50.0, 13, "Name"),
        ]);
        let found = signed_quotes(&lines, &named, &[], 170.0, &profile());
        assert_eq!(found, [vec![0, 1, 2]]);
        assert!(signed_quotes(&lines, &named[..2], &[], 170.0, &profile()).is_empty());
    }
}
