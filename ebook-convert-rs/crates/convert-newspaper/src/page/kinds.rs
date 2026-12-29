//! What a line is, read from its face, its words and its neighbours.

use std::sync::LazyLock;

use crate::extract::Rect;
use crate::geom;
use crate::group::stops;
use crate::lines::{body_size, Line};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

pub(super) static BY: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)^by\s+\S"));
/// A dateline (a city in capitals, then a colon or a dash) opens a new story.
pub(super) static DATELINE: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"^[A-Z]{3,}[A-Za-z .,’'()-]{0,40}?\s?(:|—|–)"));

/// Whether the line is story text.
pub(super) fn is_body(line: &Line, profile: &Profile) -> bool {
    if !body_size(&line.fam, line.size, profile) {
        return false;
    }
    if profile.body.is_match(&line.fam) {
        return true;
    }
    // a line that is mostly bold names or italics is still story text if enough of it is in the body face
    let faced: usize = line
        .runs
        .iter()
        .filter(|r| profile.body.is_match(&r.fam))
        .map(|r| py::length(&r.text))
        .sum();
    faced as f64 >= 0.3 * py::length(&line.text) as f64
}

/// Whether the line is set as a headline.
pub(super) fn is_head(line: &Line, profile: &Profile) -> bool {
    line.size as f64 >= profile.head_min && profile.head.is_match(&line.fam)
}

/// The small title, in capitals and a face of its own, that opens each part on a page of continuations.
pub(super) fn is_jump_head(line: &Line, profile: &Profile) -> bool {
    profile.is_jump_head_face(&line.fam, line.size)
        && line.text == line.text.to_uppercase()
        && py::split(&line.text).count() <= 6
        && line.text.chars().any(py::is_alpha)
}

/// Whether the line is a callout by its face. Callouts are never set at headline display size: a profile naming
/// such a face must not lose headlines.
pub(super) fn is_pull(line: &Line, profile: &Profile) -> bool {
    (line.size as f64) < 2.0 * profile.head_min && profile.pullquote.is_match(&line.fam)
}

/// `(story text tight above, story text close below)` in the same column, with no ruled line between.
pub(super) fn neighbours(
    lines: &[Line],
    at: usize,
    body: &[usize],
    colw: f64,
    hrules: &[Rect],
) -> (Option<usize>, Option<usize>) {
    let line = &lines[at];
    let ruled = |a: f64, b: f64| {
        hrules.iter().any(|h| {
            h[0] - 4.0 <= line.cx() && line.cx() <= h[2] + 4.0 && a - 1.0 <= h[1] && h[1] <= b + 1.0
        })
    };
    let column: Vec<usize> = body
        .iter()
        .copied()
        .filter(|&i| {
            let b = &lines[i];
            i != at
                && py::min(b.x2, line.x2) - py::max(b.x, line.x) > 0.25 * py::min(b.w(), line.w())
                && (b.x - line.x).abs() < 0.6 * colw
        })
        .collect();
    let near = -0.6 * line.h();
    let far = 2.4 * line.h();
    let above = column.iter().copied().filter(|&i| {
        let gap = line.y - lines[i].y2;
        near <= gap && gap < far
    });
    let below = column.iter().copied().filter(|&i| {
        let gap = lines[i].y - line.y2;
        near <= gap && gap < far
    });
    let up = py::first_max(above, |&a, &b| py::order(lines[a].y, lines[b].y));
    let down = py::first_min(below, |&a, &b| py::order(lines[a].y, lines[b].y));
    (
        up.filter(|&i| !ruled(lines[i].y2, line.y)),
        down.filter(|&i| !ruled(line.y2, lines[i].y)),
    )
}

/// Bold opening words set as lines of their own: the sentence runs on from them into the story text below, in
/// lower case there, or under a picture where the story starts.
pub(super) fn ledes(
    lines: &[Line],
    named: &[usize],
    body: &[usize],
    profile: &Profile,
    photos: &[Rect],
) -> Vec<usize> {
    let (low, high) = profile.body_sizes;
    let taken: std::collections::HashSet<usize> = body.iter().copied().collect();
    let mut bold: Vec<usize> = named
        .iter()
        .copied()
        .filter(|&i| {
            let l = &lines[i];
            !taken.contains(&i) && l.bold() && low <= l.size as f64 && l.size as f64 <= high
        })
        .collect();
    // from the bottom, so that a lede of several lines is followed up
    bold.sort_by(|&i, &j| py::order(-lines[i].y, -lines[j].y));
    let mut found: Vec<usize> = Vec::new();
    for i in bold {
        let l = &lines[i];
        let below = body.iter().chain(&found).copied().find(|&n| {
            let n = &lines[n];
            n.size == l.size
                && (n.x - l.x).abs() <= 4.0
                && 0.5 * l.h() < n.y - l.y
                && n.y - l.y <= 1.4 * l.h()
        });
        let Some(below) = below else {
            continue;
        };
        let opening = l.w() >= 0.75 * lines[below].w()
            && photos.iter().any(|&p| {
                let gap = l.y - p[3];
                (-4.0..=24.0).contains(&gap) && geom::x_overlap(l.rect(), p) > 0.0
            });
        if !stops(&l.text)
            && (found.contains(&below) || py::starts_lower(&lines[below].text) || opening)
        {
            found.push(i);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    #[test]
    fn a_bold_lede_belongs_to_its_story() {
        let bold = |y: f64, text: &str, w: f64| {
            let mut r = run(0.0, y, text, w);
            r.bold = true;
            r
        };
        let prof = profile();
        let lines = build(
            &[
                bold(0.0, "Opening words of the story that", 170.0),
                run(0.0, 16.0, "carry on in the plain face", 170.0),
                bold(100.0, "A subheading", 80.0),
                run(0.0, 116.0, "Then more text follows", 170.0),
            ],
            &prof,
            170.0,
            &[],
        );
        let named: Vec<usize> = (0..lines.len()).collect();
        assert_eq!(ledes(&lines, &named, &[1, 3], &prof, &[]), [0]);
    }
}
