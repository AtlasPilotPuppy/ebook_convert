//! Text runs to printed lines: words set in other faces (bold names, small capitals, italics) rejoin their line,
//! drop capitals rejoin their word, and a line never crosses a column gutter or a ruled line.
//!
//! The lines of a page are kept in one `Vec`, and later stages name them by their place in it: they are changed
//! where they are, and two lines that read the same stay two lines.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use indexmap::IndexMap;

use crate::extract::{Drawn, Rect, Run};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

static SMALL_CAPS: LazyLock<Pattern> = LazyLock::new(|| constant(r"SC(?![a-z])|SmallCaps"));
/// A byline or a dateline.
static SC_OPENING: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"^(?:by [a-z][a-z .’'-]{3,60}$|[a-z][a-z .,'’()-]{2,40}—)"));
static HYPHENATED: LazyLock<Pattern> = LazyLock::new(|| constant(r"[^\W\d_]-$"));

/// A printed line.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Right edge.
    pub x2: f64,
    /// Bottom edge.
    pub y2: f64,
    /// The face carrying most of the letters.
    pub fam: String,
    /// That face's size.
    pub size: i64,
    /// What the line says.
    pub text: String,
    /// Drawing order of its first run.
    pub order: usize,
    /// Its runs from left to right, a drop capital last.
    pub runs: Vec<Run>,
    /// What draws the run of that order.
    pub obj: Option<Drawn>,
    /// A subheading inside a story.
    pub sub: bool,
}

impl Line {
    /// Whether most of the letters are bold.
    pub fn bold(&self) -> bool {
        let total: usize = self.runs.iter().map(|r| py::length(&r.text)).sum();
        let bold: usize = self
            .runs
            .iter()
            .filter(|r| r.bold)
            .map(|r| py::length(&r.text))
            .sum();
        bold as f64 > 0.6 * total as f64
    }

    /// `[x1, y1, x2, y2]`.
    pub fn rect(&self) -> Rect {
        [self.x, self.y, self.x2, self.y2]
    }

    /// Width.
    pub fn w(&self) -> f64 {
        self.x2 - self.x
    }

    /// Height.
    pub fn h(&self) -> f64 {
        self.y2 - self.y
    }

    /// The middle, across.
    pub fn cx(&self) -> f64 {
        (self.x + self.x2) / 2.0
    }
}

/// Whether this is a size the face sets stories in: the profile's, or one learnt for a second face of the issue.
pub fn body_size(family: &str, size: i64, profile: &Profile) -> bool {
    let (low, high) = profile.body_sizes;
    (low <= size as f64 && size as f64 <= high)
        || profile
            .second_sizes
            .get(family)
            .is_some_and(|sizes| sizes.contains(&size))
}

/// Whether a run is story text by its face.
pub fn body_match(run: &Run, profile: &Profile) -> bool {
    body_size(&run.fam, run.size, profile) && profile.body.is_match(&run.fam)
}

/// The typical width of a justified line of story text on the page, or `None` where there is too little of it.
pub fn column_width(runs: &[Run], profile: &Profile) -> Option<f64> {
    let widths: Vec<f64> = runs
        .iter()
        .filter(|r| body_match(r, profile) && r.w > 110.0)
        .map(|r| r.w)
        .collect();
    if widths.len() < 12 {
        return None;
    }
    // the densest width, so that wrapped and indented lines do not pull it down
    let near = |w: f64| widths.iter().filter(move |&&v| (v - w).abs() <= 6.0);
    let (best, _) = py::first_max(widths.iter().map(|&w| (w, near(w).count())), |a, b| {
        a.1.cmp(&b.1)
    })?;
    py::median(near(best).copied())
}

/// A position in thirds of a unit, rounded half to even: where columns start.
fn third(x: f64) -> i64 {
    (x / 3.0).round_ties_even() as i64
}

fn column_edges(runs: &[Run], profile: &Profile, colw: f64) -> BTreeSet<i64> {
    let mut starts: IndexMap<i64, usize> = IndexMap::new();
    for r in runs {
        if body_match(r, profile) && r.w > 0.6 * colw {
            *starts.entry(third(r.x)).or_default() += 1;
        }
    }
    starts
        .into_iter()
        .filter(|&(_, n)| n >= 4)
        .map(|(k, _)| k)
        .collect()
}

/// What joining runs into lines looks at.
struct Page<'a> {
    profile: &'a Profile,
    colw: f64,
    edges: BTreeSet<i64>,
    lefts: Vec<f64>,
    vrules: &'a [Rect],
}

impl Page<'_> {
    /// Would `r`, joined to the line that begins with `first`, still be story text inside one column? Then a wide
    /// gap is only the spacing of a justified line.
    fn one_column(&self, first: &Run, r: &Run) -> bool {
        body_match(first, self.profile)
            && body_match(r, self.profile)
            && self.lefts.iter().any(|&e| {
                -2.0 <= first.x - e
                    && first.x - e <= 45.0
                    && r.x + r.w - e <= self.colw * 1.02 + 2.0
            })
    }

    /// Does a ruled line stand between `a` and `b` beside `y1..y2`?
    fn walled(&self, a: f64, b: f64, y1: f64, y2: f64) -> bool {
        self.vrules.iter().any(|v| {
            a - 1.0 <= v[0]
                && v[0] <= b + 1.0
                && py::min(v[3], y2) - py::max(v[1], y1) > 0.5 * (y2 - y1)
        })
    }

    /// The gap at which `r` may follow the runs of `segment`, or `None` when it may not.
    fn gap(&self, runs: &[Run], segment: &[usize], r: &Run) -> Option<f64> {
        let (first, last) = (&runs[segment[0]], &runs[segment[segment.len() - 1]]);
        let mid = r.y + r.h / 2.0;
        let gap = r.x - (last.x + last.w);
        let size = r.size.min(last.size) as f64;
        let big = r.size.max(last.size) as f64;
        let level = 0.4 * py::max(py::min(r.h, last.h), 8.0);
        if (mid - (last.y + last.h / 2.0)).abs() > level || gap < -0.8 * big {
            return None;
        }
        let spread = gap > 0.35 * size && self.one_column(first, r);
        if gap > 2.2 * size && !spread {
            return None;
        }
        if gap > 2.0 && self.walled(last.x + last.w, r.x, r.y, r.y + r.h) {
            return None;
        }
        if gap > 0.35 * size && !spread {
            let wide = r.x + r.w - first.x > self.colw * 1.06;
            if size <= self.profile.body_sizes.1 + 1.0 {
                let new_column =
                    self.edges.contains(&third(r.x)) || self.edges.contains(&third(r.x - 1.5));
                if new_column || wide || gap > 1.6 * size {
                    return None;
                }
            } else if gap > 0.7 * size || big > 1.25 * size {
                return None;
            }
        }
        Some(gap)
    }
}

/// One line of the runs of `segment`, which is not empty.
fn line_of(runs: &[Run], segment: &[usize], profile: &Profile) -> Line {
    let seg: Vec<&Run> = segment.iter().map(|&i| &runs[i]).collect();
    let weight = |r: &&Run| py::length(py::strip(&r.text));
    let face = |r: &&Run| ((r.fam.clone(), r.size), weight(r));
    let (mut fam, mut size) = py::most_common(seg.iter().map(face)).unwrap_or_default();
    // a dateline in the body family's small capitals is set larger than the text it opens: the text decides
    if size as f64 > profile.body_sizes.1 && profile.body.is_match(&fam) {
        let story = seg.iter().filter(|r| body_match(r, profile));
        if let Some(found) = py::most_common(story.map(face)) {
            (fam, size) = found;
        }
    }
    let mut text = seg[0].text.clone();
    if SMALL_CAPS.is_match(&seg[0].fam) && SC_OPENING.is_match(&text) {
        text = text.to_uppercase(); // small capitals are extracted as lower case
    }
    for pair in seg.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let gap = b.x - (a.x + a.w);
        let spaced = text.ends_with(' ')
            || b.text.starts_with(' ')
            || gap > 0.14 * a.size.max(b.size) as f64;
        if a.glue {
            // the run stops inside a word, after a ligature
            text.truncate(py::rstrip(&text).len());
            text.push_str(b.text.trim_start_matches(py::is_space));
        } else {
            if spaced {
                text.push(' ');
            }
            text.push_str(&b.text);
        }
    }
    let least = |values: &mut dyn Iterator<Item = f64>| values.reduce(py::min).unwrap_or_default();
    let most = |values: &mut dyn Iterator<Item = f64>| values.reduce(py::max).unwrap_or_default();
    Line {
        x: least(&mut seg.iter().map(|r| r.x)),
        y: least(&mut seg.iter().map(|r| r.y)),
        x2: most(&mut seg.iter().map(|r| r.x + r.w)),
        y2: most(&mut seg.iter().map(|r| r.y + r.h)),
        fam,
        size,
        text: py::split(&text).collect::<Vec<_>>().join(" "),
        order: seg.iter().map(|r| r.order).min().unwrap_or_default(),
        runs: seg.into_iter().cloned().collect(),
        obj: None,
        sub: false,
    }
}

/// Top to bottom, then left to right.
fn sort_down(lines: &mut [Line]) {
    lines.sort_by(|a, b| py::order(a.y, b.y).then_with(|| py::order(a.x, b.x)));
}

/// The printed lines of one page's runs, top to bottom. `vrules` are the upright ruled lines.
pub fn build(runs: &[Run], profile: &Profile, colw: f64, vrules: &[Rect]) -> Vec<Line> {
    let edges = column_edges(runs, profile, colw);
    let page = Page {
        profile,
        colw,
        lefts: edges.iter().map(|&k| k as f64 * 3.0).collect(),
        edges,
        vrules,
    };
    let (low, high) = profile.body_sizes;
    let is_drop = |r: &Run| {
        let letter = py::strip(&r.text);
        py::length(letter) == 1
            && letter.chars().all(py::is_alpha)
            && r.size as f64 >= 2.2 * low
            && r.h >= 2.0 * high
    };
    let (drops, mut rest): (Vec<usize>, Vec<usize>) =
        (0..runs.len()).partition(|&i| is_drop(&runs[i]));
    rest.sort_by(|&i, &j| {
        py::order(runs[i].x, runs[j].x).then_with(|| py::order(runs[i].y, runs[j].y))
    });

    // lines still open, in bands of 20 units. The order in which bands are first looked at is the order in which
    // their lines are taken up below, which decides between lines at one place.
    let mut open: IndexMap<i64, Vec<Vec<usize>>> = IndexMap::new();
    for i in rest {
        let r = &runs[i];
        let band = py::floordiv(r.y + r.h / 2.0, 20.0) as i64;
        let mut best: Option<(f64, i64, usize)> = None;
        for near in band.saturating_sub(2)..=band.saturating_add(2) {
            for (n, segment) in open.entry(near).or_default().iter().enumerate() {
                if let Some(gap) = page.gap(runs, segment, r) {
                    if best.is_none_or(|(least, _, _)| gap < least) {
                        best = Some((gap, near, n));
                    }
                }
            }
        }
        match best.and_then(|(_, near, n)| open.get_mut(&near)?.get_mut(n)) {
            Some(segment) => segment.push(i),
            None => open.entry(band).or_default().push(vec![i]),
        }
    }

    let mut out: Vec<Line> = open
        .values()
        .flatten()
        .map(|segment| line_of(runs, segment, profile))
        .collect();
    sort_down(&mut out);

    // the capital belongs to the first line beside it
    for d in drops.into_iter().map(|i| &runs[i]) {
        let beside = out.iter_mut().filter(|l| {
            let gap = l.x - (d.x + d.w);
            -2.0 <= gap && gap <= 2.5 * high && -8.0 <= l.y - d.y && l.y - d.y <= d.h * 0.45
        });
        let first = beside.reduce(|a, b| {
            if py::order(b.y, a.y)
                .then_with(|| py::order(b.x, a.x))
                .is_lt()
            {
                b
            } else {
                a
            }
        });
        let letter = py::strip(&d.text);
        match first {
            Some(line) => {
                line.x = d.x;
                line.text.insert_str(0, letter);
                line.runs.push(d.clone());
            }
            None => out.push(Line {
                x: d.x,
                y: d.y,
                x2: d.x + d.w,
                y2: d.y + d.h,
                fam: d.fam.clone(),
                size: d.size,
                text: letter.to_owned(),
                order: d.order,
                runs: vec![d.clone()],
                obj: None,
                sub: false,
            }),
        }
    }
    sort_down(&mut out);
    out
}

/// Puts two pieces of running text together, mending a hyphenated word.
pub fn join(a: &str, b: &str) -> String {
    if a.is_empty() {
        return b.to_owned();
    }
    if b.is_empty() {
        return a.to_owned();
    }
    if HYPHENATED.is_match(a) && py::starts_lower(b) {
        return format!("{}{b}", &a[..a.len() - 1]);
    }
    if a.ends_with(['—', '-', '–']) && !a.ends_with(" –") {
        return format!("{a}{b}");
    }
    format!("{a} {b}")
}

/// The running text of the lines named.
pub fn text_of(lines: &[Line], named: &[usize]) -> String {
    named
        .iter()
        .fold(String::new(), |text, &i| join(&text, &lines[i].text))
}

/// Groups the lines named that sit under one another into blocks, top to bottom. `gap` is the most space between
/// two lines of a block, in line heights (the Python default is 0.9); `same` says whether a line may follow
/// another.
pub fn stack(
    lines: &[Line],
    named: &[usize],
    gap: f64,
    same: impl Fn(&Line, &Line) -> bool,
) -> Vec<Vec<usize>> {
    let mut sorted = named.to_vec();
    sorted.sort_by(|&i, &j| {
        py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
    });
    let mut blocks: Vec<Vec<usize>> = Vec::new();
    // each block's left and right, kept as it grows
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for i in sorted {
        let line = &lines[i];
        let found = blocks
            .iter()
            .zip(&spans)
            .rposition(|(block, &(left, right))| {
                let last = &lines[block[block.len() - 1]];
                let across = py::min(right, line.x2) - py::max(left, line.x);
                across > 0.3 * py::min(line.w(), right - left)
                    && -0.7 * line.h() <= line.y - last.y2
                    && line.y - last.y2 <= gap * line.h()
                    && same(last, line)
            });
        match found {
            Some(at) => {
                blocks[at].push(i);
                spans[at] = (py::min(spans[at].0, line.x), py::max(spans[at].1, line.x2));
            }
            None => {
                blocks.push(vec![i]);
                spans.push((line.x, line.x2));
            }
        }
    }
    blocks
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The made-up profile the tests here and in `group` share.
    pub(crate) fn profile() -> Profile {
        Profile::parse(
            "body = '^Text$'\nbody_sizes = [14, 14]\nhead = '^Head$'\nhead_min = 20\n",
            "test",
        )
        .unwrap()
    }

    pub(crate) fn run(x: f64, y: f64, text: &str, w: f64) -> Run {
        Run {
            x,
            y,
            w,
            h: 16.0,
            fam: "Text".into(),
            size: 14,
            text: text.into(),
            order: 0,
            bold: false,
            glue: false,
        }
    }

    fn texts(lines: &[Line]) -> Vec<&str> {
        lines.iter().map(|l| l.text.as_str()).collect()
    }

    #[test]
    fn join_mends_hyphens() {
        assert_eq!(join("the cam-", "paign began"), "the campaign began");
        assert_eq!(join("Coca-", "Cola"), "Coca-Cola");
        assert_eq!(join("a –", "b"), "a – b");
        assert_eq!(join("a—", "b"), "a—b");
        assert_eq!((join("", "b"), join("a", "")), ("b".into(), "a".into()));
    }

    #[test]
    fn a_line_does_not_cross_a_rule() {
        let runs = [
            run(0.0, 0.0, "left column", 100.0),
            run(104.0, 0.0, "right column", 100.0),
        ];
        let found = build(&runs, &profile(), 170.0, &[[102.0, -5.0, 102.0, 40.0]]);
        assert_eq!(found.len(), 2);
    }

    #[test]
    fn a_loosely_justified_line_stays_whole() {
        let mut runs: Vec<Run> = (0..5)
            .map(|i| {
                let mut r = run(0.0, 16.0 * f64::from(i), "a full line of the column", 170.0);
                r.order = i as usize;
                r
            })
            .collect();
        runs.extend([
            run(0.0, 80.0, "the agency", 60.0),
            run(100.0, 80.0, "is", 12.0),
            run(128.0, 80.0, "asking", 42.0),
        ]);
        let found = build(&runs, &profile(), 170.0, &[]);
        assert_eq!(found.last().unwrap().text, "the agency is asking");
    }

    #[test]
    fn a_drop_capital_rejoins_its_word() {
        let mut capital = run(0.0, 0.0, "T", 24.0);
        (capital.size, capital.h) = (42, 46.0);
        let rest = run(27.0, 2.0, "he opening line of a story", 140.0);
        let found = build(&[capital.clone(), rest], &profile(), 170.0, &[]);
        assert_eq!(texts(&found), ["The opening line of a story"]);
        assert_eq!((found[0].x, found[0].runs.len()), (0.0, 2));
        let alone = build(&[capital], &profile(), 170.0, &[]);
        assert_eq!(texts(&alone), ["T"]);
    }

    #[test]
    fn a_word_cut_after_a_ligature_is_joined() {
        let mut first = run(0.0, 0.0, "an offi ", 50.0);
        first.glue = true;
        let found = build(
            &[first, run(50.0, 0.0, "cial said", 60.0)],
            &profile(),
            170.0,
            &[],
        );
        assert_eq!(texts(&found), ["an official said"]);
    }

    #[test]
    fn a_small_capital_dateline_takes_the_size_of_its_text() {
        let prof = Profile::parse("body = '^Text(SC)?$'\nbody_sizes = [14, 14]\n", "test").unwrap();
        let mut dateline = run(0.0, 0.0, "old town, ca. \u{2014}", 130.0);
        (dateline.fam, dateline.size, dateline.h) = ("TextSC".into(), 17, 19.0);
        let found = build(
            &[dateline, run(133.0, 2.0, "In it", 35.0)],
            &prof,
            170.0,
            &[],
        );
        assert_eq!((found[0].size, found[0].fam.as_str()), (14, "Text"));
        assert!(found[0].text.starts_with("OLD TOWN, CA."));
    }

    /// The face of a line is that of most of its letters, and the first seen of two equal ones; letters are
    /// counted, not bytes.
    #[test]
    fn the_face_of_a_line_counts_characters_and_keeps_the_first_of_equals() {
        let mut other = run(32.0, 0.0, "\u{e9}\u{e9}\u{e9}\u{e9}", 30.0);
        other.fam = "Italic".into();
        let found = build(
            &[run(0.0, 0.0, "abcd", 30.0), other],
            &profile(),
            170.0,
            &[],
        );
        assert_eq!(found[0].fam, "Text");
    }

    #[test]
    fn column_edges_round_halves_to_even() {
        assert_eq!((third(1.5), third(4.5), third(7.5)), (0, 2, 2));
    }

    #[test]
    fn the_column_width_is_the_densest_one() {
        let mut runs: Vec<Run> = (0..8)
            .map(|i| run(0.0, 16.0 * f64::from(i), "text", 170.0 + f64::from(i % 2)))
            .collect();
        assert_eq!(column_width(&runs, &profile()), None);
        runs.extend((0..6).map(|i| run(0.0, 200.0 + f64::from(i), "text", 120.0)));
        assert_eq!(column_width(&runs, &profile()), Some(170.5));
    }

    #[test]
    fn stacked_lines_join_the_latest_block_they_fit() {
        let prof = profile();
        let lines = build(
            &[
                run(0.0, 0.0, "one", 100.0),
                run(0.0, 16.0, "two", 100.0),
                run(200.0, 16.0, "beside", 100.0),
                run(0.0, 60.0, "apart", 100.0),
            ],
            &prof,
            170.0,
            &[],
        );
        let all: Vec<usize> = (0..lines.len()).collect();
        let found: Vec<String> = stack(&lines, &all, 0.9, |_, _| true)
            .iter()
            .map(|b| text_of(&lines, b))
            .collect();
        assert_eq!(found, ["one two", "beside", "apart"]);
        assert_eq!(stack(&lines, &all, 0.9, |_, _| false).len(), 4);
    }
}
