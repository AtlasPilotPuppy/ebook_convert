//! Digest columns: short items that each open with a bullet and a bold lead-in and end with the page that has the
//! whole story. Each item is a piece of its own; none of them is a caption, and none runs on into the next.

use std::collections::HashSet;
use std::sync::LazyLock;

use crate::extract::Rect;
use crate::geom;
use crate::lines::{join, Line};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

/// A symbol-font glyph (private use) or a printed bullet.
static BULLET: LazyLock<Pattern> = LazyLock::new(|| constant(r"^\s*[\ue000-\uf8ff■□▪◆◇●•▶►❖]+\s*"));
/// An index line, "Name ........ B2", not an item.
pub(crate) static LEADERS: LazyLock<Pattern> = LazyLock::new(|| constant(r"(\.\s?){4,}|…{2,}"));

/// An item of a digest column.
#[derive(Debug, Clone, PartialEq)]
pub struct Brief {
    /// Its lines.
    pub lines: Vec<usize>,
    /// Their bounds.
    pub rect: Rect,
    /// The words it opens with.
    pub headline: String,
    /// What it says, the page pointed to taken off.
    pub text: String,
    /// The page the item points to.
    pub target: Option<String>,
    /// The title over the column.
    pub digest: String,
    /// Where the words of the headline are printed.
    pub head_rect: Rect,
}

fn unbulleted(text: &str) -> String {
    BULLET.replace_all(text, "")
}

/// The bold words an item opens with.
fn lead_in(lines: &[Line], item: &[usize]) -> String {
    let mut out = String::new();
    for (n, &i) in item.iter().enumerate() {
        let mut bold = String::new();
        for r in &lines[i].runs {
            let text = if n == 0 {
                unbulleted(&r.text)
            } else {
                r.text.clone()
            };
            if py::strip(&text).is_empty() {
                continue;
            }
            if !r.bold {
                return join(&out, &py::spaced(&bold));
            }
            bold.push_str(&text);
        }
        out = join(&out, &py::spaced(&bold));
    }
    out
}

/// The box round the words of an item's headline, which is printed as part of its text.
fn lead_box(lines: &[Line], item: &[usize], head: &str) -> Rect {
    let letters = |text: &str| text.chars().filter(|&c| py::is_alnum(c)).count();
    let mut need = letters(head) as i64;
    let mut boxes = Vec::new();
    for r in item.iter().flat_map(|&i| &lines[i].runs) {
        let found = letters(&unbulleted(&r.text));
        if found > 0 && need > 0 {
            boxes.push([r.x, r.y, r.x + r.w, r.y + r.h]);
            need -= found as i64;
        }
    }
    geom::union(boxes).unwrap_or_else(|| lines[item[0]].rect())
}

/// Bullet-led runs of lines: the bullet line and the lines set tight under it in its column.
fn items(lines: &[Line], named: &[usize], colw: f64) -> Vec<Vec<usize>> {
    let mut ordered = named.to_vec();
    ordered.sort_by(|&i, &j| {
        py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
    });
    let mut out = Vec::new();
    for &at in &ordered {
        let first = &lines[at];
        if !BULLET.is_match(&first.text) || first.w() > 1.25 * colw {
            continue;
        }
        let mut item = vec![at];
        let mut last = first;
        for &i in &ordered {
            let l = &lines[i];
            if l.y <= last.y + 0.4 * last.h() || l.y - last.y2 > 0.7 * last.h() {
                continue;
            }
            if (l.x - first.x).abs() > 0.25 * colw
                || l.size.abs_diff(first.size) > 1
                || l.w() > 1.25 * colw
            {
                continue;
            }
            if BULLET.is_match(&l.text) {
                break;
            }
            item.push(i);
            last = l;
        }
        out.push(item);
    }
    out
}

/// What an item says, without judging whether it stands in a digest column.
fn item_of(lines: &[Line], item: Vec<usize>, profile: &Profile) -> Option<Brief> {
    let mut head = lead_in(lines, &item);
    let mut text = item
        .iter()
        .fold(String::new(), |text, &i| join(&text, &lines[i].text));
    text = unbulleted(&text);
    let words = py::split(&head).count();
    if words < 5 {
        // a bold name or two is not a title: take a few words, to say what the item is about
        head = py::split(&text)
            .take(words.max(5))
            .collect::<Vec<_>>()
            .join(" ")
            .trim_end_matches([',', ';', ':'])
            .to_owned();
    }
    if py::length(&head) < 3 || LEADERS.is_match(&text) {
        return None;
    }
    let mut target = None;
    let cut = profile.brief_ref.captures(&text).and_then(|found| {
        target = found.get(1).map(|m| m.as_str().to_owned());
        found.get(0).map(|m| m.start())
    });
    if let Some(at) = cut {
        text.truncate(py::rstrip(&text[..at]).len());
    }
    let rect = geom::union(item.iter().map(|&i| lines[i].rect()))?;
    let head_rect = lead_box(lines, &item, &head);
    Some(Brief {
        lines: item,
        rect,
        headline: head,
        text,
        target,
        digest: String::new(),
        head_rect,
    })
}

/// The digest items among the lines named, and the lines they use up, their column titles included.
pub fn find(
    lines: &[Line],
    named: &[usize],
    profile: &Profile,
    colw: f64,
) -> (Vec<Brief>, HashSet<usize>) {
    let mut found: Vec<Brief> = items(lines, named, colw)
        .into_iter()
        .filter_map(|item| item_of(lines, item, profile))
        .collect();
    // one bulleted line proves nothing, and a list inside a story points to no pages: ask for a column of pointers
    found.sort_by(|a, b| {
        py::order(a.rect[0], b.rect[0]).then_with(|| py::order(a.rect[1], b.rect[1]))
    });
    let mut columns: Vec<Vec<Brief>> = Vec::new();
    for b in found {
        match columns
            .iter_mut()
            .find(|c| (c[0].rect[0] - b.rect[0]).abs() <= 0.15 * colw)
        {
            Some(column) => column.push(b),
            None => columns.push(vec![b]),
        }
    }
    let mut out = Vec::new();
    let mut used = HashSet::new();
    for mut column in columns {
        let pointing = column.iter().filter(|b| b.target.is_some()).count();
        if pointing < 2 || (pointing as f64) < 0.6 * column.len() as f64 {
            continue;
        }
        let Some(rect) = geom::union(column.iter().map(|b| b.rect)) else {
            continue;
        };
        let mut over: Vec<usize> = named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &lines[i];
                l.size as f64 >= profile.head_min
                    && profile.head.is_match(&l.fam)
                    && l.w() <= 1.25 * colw
                    && geom::x_overlap(l.rect(), rect) > 0.5 * l.w()
                    && 0.0 <= rect[1] - l.y2
                    && rect[1] - l.y2 <= 200.0
            })
            .collect();
        over.sort_by(|&i, &j| py::order(lines[i].y, lines[j].y));
        let title = over
            .iter()
            .map(|&i| lines[i].text.as_str())
            .collect::<Vec<_>>()
            .join(" ");
        used.extend(over);
        column.sort_by(|a, b| py::order(a.rect[1], b.rect[1]));
        for mut b in column {
            b.digest = if title.is_empty() {
                "In brief".to_owned()
            } else {
                title.clone()
            };
            used.extend(&b.lines);
            out.push(b);
        }
    }
    (out, used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn item(y: f64, reference: &str, order: usize) -> [Run; 3] {
        let closing = format!("the spring floods arrive. {reference}");
        let mut runs = [
            run(40.0, y, "\u{25a0} A town council has voted", 170.0),
            run(40.0, y + 16.0, "to mend the old stone bridge before", 170.0),
            run(40.0, y + 32.0, py::strip(&closing), 140.0),
        ];
        for (n, r) in runs.iter_mut().enumerate() {
            r.order = order + n;
        }
        runs[0].bold = true;
        runs
    }

    #[test]
    fn bulleted_items_that_point_to_pages_are_stories() {
        let prof = profile();
        let runs: Vec<Run> = ["A2", "B3", ""]
            .iter()
            .enumerate()
            .flat_map(|(i, reference)| item(100.0 + 60.0 * i as f64, reference, 3 * i))
            .collect();
        let lines = build(&runs, &prof, 170.0, &[]);
        let named: Vec<usize> = (0..lines.len()).collect();
        let (found, used) = find(&lines, &named, &prof, 170.0);
        let targets: Vec<Option<&str>> = found.iter().map(|b| b.target.as_deref()).collect();
        assert_eq!(targets, [Some("A2"), Some("B3"), None]);
        assert_eq!(found[0].headline, "A town council has voted");
        assert!(found[0].text.ends_with("floods arrive."));
        assert_eq!(found[0].digest, "In brief");
        assert_eq!(used.len(), 9);
        // the headline is printed inside the item: its box covers the bold first line, not the whole item
        assert_eq!(found[0].head_rect[1], found[0].rect[1]);
        assert!(found[0].head_rect[3] < found[0].rect[3] - 20.0);
    }

    #[test]
    fn one_bulleted_line_is_not_a_digest() {
        let lines = build(
            &[run(
                40.0,
                100.0,
                "\u{25a0} A town council voted to mend the bridge. A2",
                170.0,
            )],
            &profile(),
            170.0,
            &[],
        );
        assert!(find(&lines, &[0], &profile(), 170.0).0.is_empty());
    }
}
