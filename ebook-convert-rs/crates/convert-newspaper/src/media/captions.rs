//! Captions and credits: the small type that belongs to a picture.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;

use super::{chars, is_story};
use crate::briefs::LEADERS;
use crate::extract::Rect;
use crate::geom;
use crate::group::stops;
use crate::lines::{stack, Line};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

static CREDIT: LazyLock<Pattern> = LazyLock::new(|| {
    constant(concat!(
        r"^(?:PHOTOS?\b.{0,80}|[A-Z][A-Z0-9 .,’'&-]+/\s?[A-Z][A-Z0-9 .,’'/&()-]*",
        r"|.{0,60}\b(?:GETTY IMAGES|REUTERS|ASSOCIATED PRESS|AFP|PTI|ANI))$"
    ))
});
static BY_ANYONE: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)^by\s"));

/// Photograph (its place in the list given) to the lines of its caption or credit, in the order first found.
pub type Captions = IndexMap<usize, Vec<usize>>;

/// Whether the text reads as a picture credit.
pub fn is_credit_text(text: &str) -> bool {
    py::length(text) < 90
        && text.chars().filter(|&c| py::is_digit(c)).count() < 3
        && CREDIT.is_match(text)
}

/// A sideways credit as a line, so that it can be handled like any other.
pub fn side_line(rect: Rect, text: &str) -> Line {
    Line {
        x: rect[0],
        y: rect[1],
        x2: rect[2],
        y2: rect[3],
        fam: String::new(),
        size: 0,
        text: text.to_owned(),
        order: 0,
        runs: Vec::new(),
        obj: None,
        sub: false,
    }
}

/// How likely this block of small type belongs to that picture (lower is better).
fn nearness(block: Rect, photo: Rect) -> Option<f64> {
    let across = geom::x_overlap(block, photo);
    let down = geom::y_overlap(block, photo);
    let mut options = Vec::new();
    let under = block[1] - photo[3];
    if across > 20.0 && (-8.0..=75.0).contains(&under) {
        options.push(py::max(0.0, under));
    }
    let side = py::max(block[0] - photo[2], photo[0] - block[2]);
    if down > 8.0 && (-5.0..=45.0).contains(&side) {
        options.push(20.0 + side);
    }
    let over = photo[1] - block[3];
    if across > 20.0 && (-5.0..=35.0).contains(&over) {
        options.push(40.0 + photo[1] - block[3]);
    }
    options.into_iter().reduce(py::min)
}

/// Is this the head of a run of text rather than a caption? Its last line is full, and more follows at the same
/// pitch, size and left edge: in the same face, or in another while the sentence is still open.
fn runs_on(lines: &[Line], named: &[usize], block: &[usize]) -> bool {
    let Some((&at, before)) = block.split_last() else {
        return false;
    };
    let last = &lines[at];
    let pitch = match before.last() {
        Some(&previous) => last.y - lines[previous].y,
        None => 1.15 * last.h(),
    };
    let mine = || block.iter().map(|&i| &lines[i]);
    let left = mine().map(|l| l.x).reduce(py::min).unwrap_or(last.x);
    let right = mine().map(|l| l.x2).reduce(py::max).unwrap_or(last.x2);
    named
        .iter()
        .filter(|i| !block.contains(i))
        .map(|&i| &lines[i])
        .filter(|l| {
            l.size == last.size
                && (l.x - left).abs() <= 4.0
                && 0.5 * pitch < l.y - last.y
                && l.y - last.y <= 1.25 * pitch
        })
        .any(|l| {
            // ragged text is rarely shorter mid-run
            last.x2 - left >= 0.75 * (py::max(right, l.x2) - left)
                && ((l.fam == last.fam && block.len() > 1) || !stops(&last.text))
        })
}

fn bounds(lines: &[Line], named: &[usize]) -> Option<Rect> {
    geom::union(named.iter().map(|&i| lines[i].rect()))
}

/// The search for the captions of one page's pictures.
struct Search<'a> {
    lines: &'a [Line],
    named: &'a [usize],
    photos: &'a [Rect],
    profile: &'a Profile,
    colw: f64,
    /// The lines of credits.
    used: HashSet<usize>,
    /// The lines already in a caption.
    taken: HashSet<usize>,
    captions: Captions,
}

impl Search<'_> {
    fn small(&self) -> f64 {
        self.profile.body_sizes.1 + 1.0
    }

    fn credits(&mut self) -> Captions {
        let profile = self.profile;
        let mut out = Captions::new();
        for &i in self.named {
            let l = &self.lines[i];
            let credit = l.size as f64 <= self.small()
                && (profile.is_credit_face(&l.fam, l.size)
                    || (py::length(&l.text) < 90
                        && (l.size as f64) < profile.body_sizes.1
                        && CREDIT.is_match(&l.text)));
            if !credit {
                continue;
            }
            let near = self.photos.iter().enumerate().filter_map(|(n, p)| {
                let under = l.y - p[3];
                ((-30.0..=55.0).contains(&under) && p[0] - 35.0 <= l.cx() && l.cx() <= p[2] + 35.0)
                    .then(|| ((l.y - p[3]).abs(), n))
            });
            if let Some((_, n)) = py::first_min(near, |a, b| py::order(a.0, b.0)) {
                out.entry(n).or_default().push(i);
                self.used.insert(i);
            }
        }
        out
    }

    /// Gives the lines of a block that no caption has to a picture's caption.
    fn give(&mut self, photo: usize, block: &[usize]) {
        let free = block.iter().filter(|i| !self.taken.contains(i)).copied();
        self.captions.entry(photo).or_default().extend(free);
        self.taken.extend(block);
    }

    /// The captions set in the faces the profile names.
    fn by_face(&mut self) {
        let profile = self.profile;
        let faced: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &self.lines[i];
                !self.used.contains(&i)
                    && profile.is_caption_face(&l.fam, l.size)
                    && !BY_ANYONE.is_match(&l.text)
                    && !LEADERS.is_match(&l.text)
            })
            .collect();
        let mut blocks = stack(self.lines, &faced, 0.9, |a, b| a.size.abs_diff(b.size) <= 1);
        for block in &mut blocks {
            // the lines of a caption that opens in one face and runs on in another
            while let Some(more) = self.next_line(block) {
                block.push(more);
            }
        }
        for block in blocks {
            // a column of a face that also sets stories here, far longer than any caption, is one of them, and so is
            // type of that face that merely stands beside a picture
            let told = profile.second_faces.contains(&self.lines[block[0]].fam);
            if told && block.len() > 10 {
                continue;
            }
            let Some(rect) = bounds(self.lines, &block) else {
                continue;
            };
            let near = self.photos.iter().enumerate().filter_map(|(n, &p)| {
                if told && geom::x_overlap(rect, p) < 0.5 * (rect[2] - rect[0]) {
                    return None;
                }
                nearness(rect, p).map(|d| (d, n))
            });
            if let Some((_, n)) = py::first_min(near, |a, b| py::order(a.0, b.0)) {
                self.give(n, &block);
            }
        }
    }

    fn next_line(&self, block: &[usize]) -> Option<usize> {
        let last = &self.lines[*block.last()?];
        let rect = bounds(self.lines, block)?;
        self.named.iter().copied().find(|&i| {
            let l = &self.lines[i];
            let below = l.y - last.y2 + 3.0;
            !self.used.contains(&i)
                && !block.contains(&i)
                && l.size.abs_diff(last.size) <= 1
                && !is_story(l, self.profile)
                && 0.0 <= below
                && below <= 0.6 * l.h() + 3.0
                && l.x >= rect[0] - 8.0
                && l.x2 <= rect[2] + 30.0
        })
    }

    /// The first block of `under` that stands right under the picture, says more than `least` characters and does
    /// not run on as text does.
    fn first_under(
        &self,
        blocks: Vec<Vec<usize>>,
        photo: Rect,
        least: usize,
    ) -> Option<Vec<usize>> {
        blocks.into_iter().find(|block| {
            self.lines[block[0]].y - photo[3] <= 24.0
                && chars(self.lines, block) > least
                && !runs_on(self.lines, self.named, block)
        })
    }

    fn free(&self, i: usize) -> bool {
        !self.used.contains(&i)
            && !self.taken.contains(&i)
            && !BY_ANYONE.is_match(&self.lines[i].text)
    }

    /// Type set unlike a column right under a picture: bold, wider than a column, or centred on a wide picture.
    fn set_apart(&mut self) {
        for n in 0..self.photos.len() {
            if self.captions.contains_key(&n) {
                continue;
            }
            let p = self.photos[n];
            let wide = p[2] - p[0];
            let under: Vec<usize> = self
                .named
                .iter()
                .copied()
                .filter(|&i| {
                    let l = &self.lines[i];
                    self.free(i)
                        && l.size as f64 <= self.small()
                        && -4.0 <= l.y - p[3]
                        && l.y - p[3] <= 90.0
                        && l.x >= p[0] - 12.0
                        && l.x2 <= p[2] + 12.0
                        && (l.bold()
                            || l.w() > 1.15 * self.colw
                            || (wide > 1.5 * self.colw
                                && (l.cx() - (p[0] + p[2]) / 2.0).abs() < 8.0
                                && l.w() < wide - 20.0))
                })
                .collect();
            let blocks = stack(self.lines, &under, 0.6, |a, b| a.size.abs_diff(b.size) <= 1);
            if let Some(block) = self.first_under(blocks, p, 20) {
                self.captions.entry(n).or_default().extend(&block);
                self.taken.extend(block);
            }
        }
    }

    /// No caption face matched: the small type of another face right under a picture.
    fn other_face(&mut self) {
        for n in 0..self.photos.len() {
            if self.captions.contains_key(&n) {
                continue;
            }
            let p = self.photos[n];
            let under: Vec<usize> = self
                .named
                .iter()
                .copied()
                .filter(|&i| {
                    let l = &self.lines[i];
                    self.free(i)
                        && (l.size as f64) < self.small()
                        && !is_story(l, self.profile)
                        && -4.0 <= l.y - p[3]
                        && l.y - p[3] <= 110.0
                        && l.x >= p[0] - 10.0
                        && l.x2 <= p[2] + 10.0
                })
                .collect();
            let blocks = stack(self.lines, &under, 0.7, |a, b| {
                a.fam == b.fam && a.size.abs_diff(b.size) <= 1
            });
            if let Some(block) = self.first_under(blocks, p, 25) {
                self.captions.entry(n).or_default().extend(&block);
                self.taken.extend(block);
            }
        }
    }
}

/// `(captions, credits)` of the photographs, from the lines named.
pub fn captions(
    lines: &[Line],
    named: &[usize],
    photos: &[Rect],
    profile: &Profile,
    colw: f64,
) -> (Captions, Captions) {
    let mut search = Search {
        lines,
        named,
        photos,
        profile,
        colw,
        used: HashSet::new(),
        taken: HashSet::new(),
        captions: Captions::new(),
    };
    let credits = search.credits();
    search.by_face();
    search.set_apart();
    search.other_face();
    (search.captions, credits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn built(runs: &[Run]) -> Vec<Line> {
        build(runs, &profile(), 170.0, &[])
    }

    #[test]
    fn text_that_runs_on_under_a_picture_is_not_its_caption() {
        let full: Vec<Run> = (0..6)
            .map(|i| {
                run(
                    0.0,
                    16.0 * f64::from(i),
                    "a full line of running text",
                    170.0,
                )
            })
            .collect();
        let found = built(&full);
        let every: Vec<usize> = (0..found.len()).collect();
        assert!(runs_on(&found, &every, &every[..3]));
        assert!(!runs_on(&found, &every, &every));
        let short = built(&[
            run(0.0, 0.0, "a caption of two lines that", 170.0),
            run(0.0, 16.0, "ends.", 40.0),
            run(0.0, 32.0, "Story text starts here and", 170.0),
        ]);
        assert!(!runs_on(&short, &[0, 1, 2], &[0, 1]));
    }

    #[test]
    fn a_credit_and_a_caption_go_to_the_picture_over_them() {
        let small = |y: f64, text: &str, family: &str| {
            let mut r = run(0.0, y, text, 150.0);
            (r.fam, r.size, r.h) = (family.into(), 11, 13.0);
            r
        };
        let prof = Profile::parse(
            "body = '^Text$'\nbody_sizes = [14, 14]\ncaption_faces = [['^Cap$', 11, 11]]\n",
            "test",
        )
        .unwrap();
        let lines = build(
            &[
                small(303.0, "PAT DOE/AGENCY", "Other"),
                small(320.0, "The made up quay at noon.", "Cap"),
            ],
            &prof,
            170.0,
            &[],
        );
        let photos = [[0.0, 0.0, 300.0, 300.0]];
        let (captions, credits) = captions(&lines, &[0, 1], &photos, &prof, 170.0);
        assert_eq!(credits, [(0, vec![0])].into_iter().collect::<Captions>());
        assert_eq!(captions, [(0, vec![1])].into_iter().collect::<Captions>());
    }

    #[test]
    fn a_credit_reads_as_one() {
        assert!(is_credit_text("PAT DOE/AGENCY"));
        assert!(is_credit_text("Courtesy of REUTERS"));
        assert!(!is_credit_text("PAT DOE/AGENCY 123"));
        assert!(!is_credit_text("a line of the story"));
    }
}
