//! Bylines: who a story is by.

use std::collections::HashSet;
use std::sync::LazyLock;

use super::kinds::{is_head, BY};
use crate::geom;
use crate::group::{stops, Byline};
use crate::lines::{join, Line};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

/// A news agency named alone over a story signs it, in any English-language paper.
static WIRE: LazyLock<Pattern> = LazyLock::new(|| {
    constant(concat!(
        r"(?i)^(reuters|(the )?associated press|agence france-presse|field level media|bloomberg news|",
        r"tribune news service|press trust of india)$"
    ))
});
static PUNCTUATED: LazyLock<Pattern> = LazyLock::new(|| constant(r"[.!?;,]$"));
static NOT_A_NAME: LazyLock<Pattern> = LazyLock::new(|| constant(r"\d|[.!?;]$"));
static ENDS_A_SENTENCE: LazyLock<Pattern> = LazyLock::new(|| constant(r"[.!?]$"));
static A_WORD: LazyLock<Pattern> = LazyLock::new(|| constant(r"[A-Za-z]{3}"));
static HANGING: LazyLock<Pattern> = LazyLock::new(|| constant(r"(,|\band|\bAND|&)$"));
static ANOTHER: LazyLock<Pattern> = LazyLock::new(|| constant(r"^(and|AND)\s"));

/// Is most of the line set in a byline face? A bold colon on a line of story text does not make it a byline.
fn byline_face(line: &Line, profile: &Profile) -> bool {
    let letters = |r: &crate::extract::Run| py::length(py::strip(&r.text));
    let total: usize = line.runs.iter().map(letters).sum();
    let faced: usize = line
        .runs
        .iter()
        .filter(|r| profile.is_byline_face(&r.fam, r.size))
        .map(letters)
        .sum();
    2 * faced > total
}

/// A dateline with story text after it: "CITY: the first words".
fn opens_story(line: &Line, profile: &Profile) -> bool {
    super::kinds::DATELINE.is_match(&line.text)
        && !BY.is_match(&line.text)
        && line.runs.iter().any(|r| profile.body.is_match(&r.fam))
}

/// Does this line open a byline? `above`: is there story text tight above it in its column?
fn byline_start(line: &Line, profile: &Profile, colw: f64, above: bool) -> bool {
    if opens_story(line, profile) {
        return false;
    }
    let face = byline_face(line, profile);
    let text = line.text.as_str();
    // "by" and a name in bold, set in small capitals that are read as lower case
    if line.bold()
        && text.starts_with("by ")
        && py::split(text).count() <= 6
        && line.w() < 0.92 * colw
        && !PUNCTUATED.is_match(text)
    {
        return true;
    }
    if WIRE.is_match(text) && !above && line.size as f64 <= profile.head_min + 1.0 {
        return true;
    }
    let words = py::split(text).count();
    let capitals = py::split(text)
        .filter(|w| w.chars().next().is_some_and(char::is_uppercase))
        .count();
    let length = py::length(text);
    let name_like = length < 70
        && !NOT_A_NAME.is_match(text)
        && words > 1
        && capitals as f64 >= 0.6 * words as f64;
    let by = BY.is_match(text);
    if let Some(pattern) = &profile.byline {
        if pattern.is_match(text) {
            if face {
                return true;
            }
            if !by {
                // a bare name is a byline only where it stands apart from the text
                return profile.byline_faces.is_empty()
                    && !above
                    && (line.bold() || !profile.body.is_match(&line.fam));
            }
        } else if !by {
            return false;
        }
    }
    if by && length < 90 {
        // a sentence can start with "By" too: ask for names, or a face of its own
        return face
            || (name_like && (line.w() < 0.92 * colw || !profile.body.is_match(&line.fam)));
    }
    face && !above
        && length < 80
        && !ENDS_A_SENTENCE.is_match(text)
        && A_WORD.is_match(text)
        && !text
            .chars()
            .next_back()
            .is_some_and(|c| stops(c.encode_utf8(&mut [0; 4])))
}

/// What the lines of a byline say, set out as names.
fn worded(lines: &[Line], block: &[usize]) -> String {
    let mut text = String::new();
    for &i in block {
        if !lines[i].text.contains('@') {
            text = join(&text, &lines[i].text);
        }
    }
    if text.starts_with("by ") {
        text = py::split(&text)
            .map(|w| {
                if w == "and" || w != w.to_lowercase() {
                    w.to_owned()
                } else {
                    py::capitalize(w)
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    if py::is_upper(&text) {
        text = py::split(&text)
            .map(|w| {
                if w == "II" || w == "III" {
                    w.to_owned()
                } else {
                    py::capitalize(w)
                }
            })
            .collect::<Vec<_>>()
            .join(" ")
            .replace(" And ", " and ");
    }
    text
}

/// The page whose bylines are looked for.
struct Search<'a> {
    lines: &'a [Line],
    profile: &'a Profile,
    colw: f64,
    body: &'a [usize],
}

impl Search<'_> {
    fn above(&self, at: usize) -> bool {
        let l = &self.lines[at];
        self.body.iter().any(|&i| {
            let b = &self.lines[i];
            let gap = l.y - b.y2;
            i != at
                && (b.x - l.x).abs() < 0.3 * self.colw
                && -3.0 <= gap
                && gap < 2.2 * l.h()
                && !BY.is_match(&b.text)
        })
    }

    /// Does `n` carry on the byline that `first` opens and `last` ends?
    fn more(&self, first: usize, last: usize, n: usize) -> bool {
        let (profile, colw) = (self.profile, self.colw);
        let (line, last, at, n) = (&self.lines[first], &self.lines[last], n, &self.lines[n]);
        let length = py::length(&n.text);
        ANOTHER.is_match(&n.text)
            || HANGING.is_match(&last.text)
            || byline_face(n, profile)
            || n.text.contains('@')
            || (length < 45
                && py::is_upper(&n.text)
                && !(self.body.contains(&at) && n.w() > 0.7 * colw))
            // the writer's paper or agency, set smaller under the name
            || (n.fam == line.fam
                && n.size < line.size
                && (n.x - line.x).abs() <= 6.0
                && length < 45
                && !self.body.contains(&at)
                && !ENDS_A_SENTENCE.is_match(&n.text))
            || (n.fam == line.fam
                && n.size == line.size
                // names stacked on one axis, each short of the column: the byline runs on
                && (!profile.body.is_match(&n.fam)
                    || (line.w() < 0.85 * colw
                        && n.w() < 0.85 * colw
                        && (n.cx() - line.cx()).abs() <= 6.0)))
    }

    /// The lines of the byline that `ordered[at]` opens.
    fn block(&self, ordered: &[usize], at: usize, used: &HashSet<usize>) -> Vec<usize> {
        let first = ordered[at];
        let line = &self.lines[first];
        let mut block = vec![first];
        for &i in &ordered[at + 1..] {
            let n = &self.lines[i];
            let end = *block.last().unwrap_or(&first);
            let last = &self.lines[end];
            if n.y - last.y2 > 0.9 * last.h() {
                break;
            }
            let Some(held) = geom::union(block.iter().map(|&k| self.lines[k].rect())) else {
                break;
            };
            if used.contains(&i)
                || n.y < last.y + 0.4 * last.h()
                || geom::x_overlap(n.rect(), held) <= 0.0
                || ((n.x - line.x).abs() > 0.5 * self.colw
                    && (n.cx() - line.cx()).abs() > 0.25 * self.colw)
                || is_head(n, self.profile)
            {
                continue;
            }
            if opens_story(n, self.profile) || !self.more(first, end, i) {
                break;
            }
            block.push(i);
            if block.len() >= 6 {
                break;
            }
        }
        block
    }
}

/// The bylines among the lines named, and the lines they use up. `body` are the lines of story text.
pub(super) fn find_bylines(
    lines: &[Line],
    named: &[usize],
    profile: &Profile,
    colw: f64,
    body: &[usize],
) -> (Vec<Byline>, HashSet<usize>) {
    let search = Search {
        lines,
        profile,
        colw,
        body,
    };
    let mut found = Vec::new();
    let mut used = HashSet::new();
    let mut ordered = named.to_vec();
    ordered.sort_by(|&i, &j| {
        py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
    });
    for (at, &i) in ordered.iter().enumerate() {
        if used.contains(&i) || !byline_start(&lines[i], profile, colw, search.above(i)) {
            continue;
        }
        let block = search.block(&ordered, at, &used);
        used.extend(&block);
        let Some(rect) = geom::union(block.iter().map(|&k| lines[k].rect())) else {
            continue;
        };
        let text = worded(lines, &block);
        found.push(Byline {
            lines: block,
            rect,
            text,
        });
    }
    (found, used)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lines::build;
    use crate::lines::tests::run;

    fn signed() -> Profile {
        Profile::parse(
            "body = '^Text$'\nbody_sizes = [14, 14]\nhead = '^Head$'\nhead_min = 20\n\
             byline = '^[A-Z][A-Za-z ]+$'\nbyline_faces = [['^Sign$', 12, 14]]\n",
            "test",
        )
        .unwrap()
    }

    #[test]
    fn a_dateline_with_a_bold_colon_is_not_a_byline() {
        let prof = signed();
        let mut city = run(0.0, 0.0, "NEW TOWN", 60.0);
        (city.fam, city.size) = ("Sign".into(), 13);
        let mut colon = run(60.0, 0.0, ": ", 4.0);
        colon.fam = "Sign".into();
        let line = build(
            &[city, colon, run(64.0, 0.0, "Nothing much", 90.0)],
            &prof,
            170.0,
            &[],
        )
        .remove(0);
        assert!(!byline_start(&line, &prof, 170.0, false));
        let mut name = run(0.0, 0.0, "Pat Doe", 60.0);
        name.fam = "Sign".into();
        let signed = build(&[name], &prof, 170.0, &[]).remove(0);
        assert!(byline_start(&signed, &prof, 170.0, false));
    }

    #[test]
    fn names_in_one_case_are_capitalised() {
        let prof = signed();
        let lines = build(
            &[
                run(0.0, 0.0, "PAT DOE AND", 80.0),
                run(0.0, 16.0, "SAM ROE III", 80.0),
            ],
            &prof,
            170.0,
            &[],
        );
        assert_eq!(worded(&lines, &[0, 1]), "Pat Doe and Sam Roe III");
        let lines = build(
            &[run(0.0, 0.0, "by pat doe and sam roe", 120.0)],
            &prof,
            170.0,
            &[],
        );
        assert_eq!(worded(&lines, &[0]), "By Pat Doe and Sam Roe");
    }
}
