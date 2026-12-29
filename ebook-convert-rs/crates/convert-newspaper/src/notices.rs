//! Pages of notices (deaths, tributes): columns of justified small text in a face the paper does not use for its
//! stories, each notice opened by a name in larger or bold type. Layout tells them from advertisements.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;

use crate::extract::Rect;
use crate::geom;
use crate::lines::Line;
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

static ENDS_A_SENTENCE: LazyLock<Pattern> =
    LazyLock::new(|| Pattern::new(r"[a-z]{3}\.$").expect("a constant pattern compiles"));

/// One notice.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The line that opens it.
    pub name: usize,
    /// The text under the name, one list per column it runs through.
    pub columns: Vec<Vec<usize>>,
}

/// Left edges and widths of the long stacks of justified text, left to right.
fn columns(lines: &[Line], named: &[usize], profile: &Profile, colw: f64) -> Vec<(f64, f64)> {
    let mut at: IndexMap<i64, Vec<&Line>> = IndexMap::new();
    for l in named.iter().map(|&i| &lines[i]) {
        if l.size as f64 <= profile.body_sizes.1 && l.w() >= 0.95 * colw {
            at.entry((l.x / 8.0).round_ties_even() as i64)
                .or_default()
                .push(l);
        }
    }
    let mut out = Vec::new();
    for stacked in at.values() {
        let near = |width: f64| {
            stacked
                .iter()
                .filter(|o| (o.w() - width).abs() <= 3.0)
                .count()
        };
        let widths = stacked.iter().map(|l| (l.w(), near(l.w())));
        let Some((width, many)) = py::first_max(widths, |a, b| a.1.cmp(&b.1)) else {
            continue;
        };
        if many >= 15 && width <= 1.6 * colw {
            if let Some(x) = stacked.iter().map(|l| l.x).reduce(py::min) {
                out.push((x, width));
            }
        }
    }
    out.sort_by(|a, b| py::order(a.0, b.0).then_with(|| py::order(a.1, b.1)));
    out
}

/// Which lines of a column open a notice.
fn names(lines: &[Line], column: &[usize], x: f64, usual: i64) -> Vec<bool> {
    column
        .iter()
        .enumerate()
        .map(|(i, &at)| {
            let l = &lines[at];
            let below = column[i + 1..]
                .iter()
                .map(|&n| &lines[n])
                .find(|n| n.y > l.y + 0.4 * l.h());
            (l.x - x).abs() <= 6.0
                && l.size > usual
                && py::length(&l.text) < 60
                && !ENDS_A_SENTENCE.is_match(&l.text) // an initial may close a name
                && below.is_some_and(|below| {
                    let gap = below.y - l.y2;
                    -0.5 * l.h() <= gap && gap <= 2.0 * l.h() && below.size <= l.size
                })
        })
        .collect()
}

/// The notices among the lines named and the family they are set in, for a page set as notices.
pub fn find(
    lines: &[Line],
    named: &[usize],
    profile: &Profile,
    colw: f64,
    hrules: &[Rect],
) -> (Vec<Notice>, Option<String>) {
    let none = (Vec::new(), None);
    let hi = profile.body_sizes.1;
    let faces = named
        .iter()
        .map(|&i| &lines[i])
        .filter(|l| l.size as f64 <= hi && l.w() >= 0.95 * colw)
        .map(|l| (l.fam.as_str(), 1));
    let Some(family) = py::most_common(faces) else {
        return none;
    };
    let mine: Vec<usize> = named
        .iter()
        .copied()
        .filter(|&i| lines[i].fam == family)
        .collect();
    let found = columns(lines, &mine, profile, colw);
    if found.len() < 2
        || profile.body.is_match(family)
        || profile.caption_faces.iter().any(|f| f.matches(family, hi))
        || mine
            .iter()
            .any(|&i| lines[i].size as f64 >= profile.head_min)
    {
        return none;
    }
    let sizes = mine
        .iter()
        .map(|&i| lines[i].size)
        .filter(|&size| size as f64 <= hi)
        .map(|size| (size, 1));
    let Some(usual) = py::most_common(sizes) else {
        return none;
    };
    let placed: Vec<Vec<usize>> = found
        .iter()
        .map(|&(x, width)| {
            let mut column: Vec<usize> = mine
                .iter()
                .copied()
                .filter(|&i| {
                    let l = &lines[i];
                    x - 4.0 <= l.x && l.x2 <= x + width + 8.0 && l.size as f64 <= profile.head_min
                })
                .collect();
            column.sort_by(|&i, &j| {
                py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
            });
            column
        })
        .collect();

    let flags: Vec<Vec<bool>> = found
        .iter()
        .zip(&placed)
        .map(|(&(x, _), column)| names(lines, column, x, usual))
        .collect();
    let heads: Vec<&Line> = placed
        .iter()
        .zip(&flags)
        .flat_map(|(column, flags)| column.iter().zip(flags))
        .filter(|(_, &flag)| flag)
        .map(|(&i, _)| &lines[i])
        .collect();
    let ruled = heads
        .iter()
        .filter(|l| {
            hrules.iter().any(|&h| {
                -4.0 <= l.y - h[1]
                    && l.y - h[1] <= 3.0 * l.h()
                    && geom::x_overlap(h, l.rect()) > 0.0
            })
        })
        .count();
    // a column of job or sales listings opens its items with the same few towns: names differ
    let different: HashSet<&str> = heads.iter().map(|l| l.text.as_str()).collect();
    if heads.len() < 3
        || 2 * ruled < heads.len()
        || (different.len() as f64) < 0.8 * heads.len() as f64
    {
        return none;
    }

    let mut out: Vec<Notice> = Vec::new();
    for (column, flags) in placed.iter().zip(&flags) {
        // whether this column has a notice of its own to add to
        let mut open = false;
        for (&i, &flag) in column.iter().zip(flags) {
            if flag {
                out.push(Notice {
                    name: i,
                    columns: vec![Vec::new()],
                });
                open = true;
                continue;
            }
            let Some(last) = out.last_mut() else {
                continue;
            };
            if !open {
                // the text at the head of a column runs on from the notice before
                last.columns.push(Vec::new());
                open = true;
            }
            if let Some(current) = last.columns.last_mut() {
                current.push(i);
            }
        }
    }
    out.retain(|n| n.columns.iter().any(|c| !c.is_empty()));
    (out, Some(family.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn page(names: [&str; 6]) -> (Vec<Line>, Vec<Rect>) {
        let (mut runs, mut rules) = (Vec::new(), Vec::new());
        let times = |x: f64, y: f64, text: &str, w: f64, size: i64| {
            let mut r: Run = run(x, y, text, w);
            (r.fam, r.size, r.h) = ("Times".into(), size, size as f64 + 2.0);
            r
        };
        for (c, x) in [0.0, 260.0].into_iter().enumerate() {
            for n in 0..3 {
                let top = 100.0 + 110.0 * n as f64;
                rules.push([x, top - 6.0, x + 242.0, top - 5.0]);
                runs.push(times(x, top, names[c * 3 + n], 90.0, 13));
                runs.extend((0..6).map(|i| {
                    let y = top + 16.0 + 12.0 * f64::from(i);
                    times(
                        x,
                        y,
                        "a line of the notice, set to the full width",
                        242.0,
                        11,
                    )
                }));
            }
        }
        (build(&runs, &profile(), 190.0, &[]), rules)
    }

    #[test]
    fn columns_of_names_and_text_are_notices() {
        let (lines, rules) = page([
            "One, A", "Two, B", "Three, C", "Four, D", "Five, E", "Six, F",
        ]);
        let named: Vec<usize> = (0..lines.len()).collect();
        let (found, family) = find(&lines, &named, &profile(), 190.0, &rules);
        assert_eq!((family.as_deref(), found.len()), (Some("Times"), 6));
        assert!(found.iter().all(|n| n.columns[0].len() == 6));
    }

    #[test]
    fn listings_that_repeat_their_headings_are_not() {
        let (lines, rules) = page(["Springfield, ST"; 6]);
        let named: Vec<usize> = (0..lines.len()).collect();
        assert_eq!(
            find(&lines, &named, &profile(), 190.0, &rules),
            (Vec::new(), None)
        );
    }
}
