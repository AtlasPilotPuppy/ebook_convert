//! Advertisements: large areas of pictures and type the paper does not use for its stories, and the pages of sold
//! notices.

use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;

use super::{chars, is_story, stem};
use crate::extract::{Page, Rect};
use crate::geom;
use crate::group;
use crate::lines::Line;
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

static PHONE: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"(?<!\d)(?:\d{10}|\d{5}[ -]\d{5}|\(?\d{3}\)?[-. ]\d{3}[-. ]\d{4})(?!\d)")
        .expect("a constant pattern compiles")
});

/// Is this a page of sold notices: telephone numbers everywhere and next to no story text?
pub fn classified(lines: &[Line], named: &[usize], profile: &Profile) -> bool {
    let numbers = named.iter().filter(|&&i| PHONE.is_match(&lines[i].text));
    if numbers.count() < 12 {
        return false;
    }
    let story: usize = named
        .iter()
        .filter(|&&i| is_story(&lines[i], profile))
        .map(|&i| py::length(&lines[i].text))
        .sum();
    (story as f64) < 0.05 * chars(lines, named) as f64
}

/// A block of small type cut at its gutters: one box for each column.
pub fn columns_in(rect: Rect, lines: &[Line], named: &[usize]) -> Vec<Rect> {
    let inside: Vec<&Line> = named
        .iter()
        .map(|&i| &lines[i])
        .filter(|l| geom::centre_in(l.rect(), rect, 0.0))
        .collect();
    if inside.is_empty() {
        return vec![rect];
    }
    let mut widths: Vec<f64> = inside.iter().map(|l| l.w()).collect();
    widths.sort_by(|a, b| py::order(*a, *b));
    let wide = widths[9 * inside.len() / 10];
    let mut spans: Vec<(f64, f64)> = inside
        .iter()
        .filter(|l| l.w() <= 1.15 * wide) // a heading over two columns is wider
        .map(|l| (l.x, l.x2))
        .collect();
    spans.sort_by(|a, b| py::order(a.0, b.0).then_with(|| py::order(a.1, b.1)));
    let mut runs: Vec<(f64, f64)> = Vec::new();
    for (x1, x2) in spans {
        match runs.last_mut() {
            Some(last) if x1 < last.1 - 2.0 => last.1 = py::max(last.1, x2),
            _ => runs.push((x1, x2)),
        }
    }
    let out: Vec<Rect> = runs
        .into_iter()
        .filter(|(x1, x2)| x2 - x1 >= 0.5 * wide)
        .map(|(x1, x2)| [x1, rect[1], x2, rect[3]])
        .collect();
    if out.is_empty() {
        vec![rect]
    } else {
        out
    }
}

/// What a classified page holds besides the advertisements found on it: its listings, a column at a time, and its
/// coloured panels.
pub fn classified_ads(
    page: &Page,
    lines: &[Line],
    named: &[usize],
    tables: &[Rect],
    ads: &[Rect],
) -> Vec<Rect> {
    let mut out: Vec<Rect> = tables
        .iter()
        .flat_map(|&t| columns_in(t, lines, named))
        .collect();
    let total = page.width * page.height;
    for shape in &page.shapes {
        let rect = shape.rect;
        if rect[2] - rect[0] > 100.0
            && rect[3] - rect[1] > 60.0
            && geom::area(rect) < 0.3 * total
            && rect[1] > 0.12 * page.height
        {
            let covered: f64 = ads
                .iter()
                .chain(&out)
                .map(|&a| geom::overlap(rect, a))
                .sum();
            if covered < 0.3 * geom::area(rect) {
                out.push(rect);
            }
        }
    }
    out
}

/// What the search for advertisements looks at.
#[derive(Debug, Clone, Copy)]
pub struct Sheet<'a> {
    /// The page.
    pub page: &'a Page,
    /// The page's lines.
    pub lines: &'a [Line],
    /// Which of them are in play.
    pub named: &'a [usize],
    /// The pictures, their pieces joined.
    pub images: &'a [Rect],
    /// The publication's profile, as widened for this page.
    pub profile: &'a Profile,
    /// The stems of the paper's own type families.
    pub house: &'a BTreeSet<String>,
    /// The page's column width.
    pub colw: f64,
    /// The lines of the notices printed on the page, which no advertisement holds.
    pub notices: &'a HashSet<usize>,
}

/// The sheet with the ruled lines of its page.
struct Search<'a> {
    sheet: Sheet<'a>,
    hrules: Vec<Rect>,
    vrules: Vec<Rect>,
}

impl Search<'_> {
    fn total(&self) -> f64 {
        self.sheet.page.width * self.sheet.page.height
    }

    fn line(&self, i: usize) -> &Line {
        &self.sheet.lines[i]
    }

    fn inside(&self, named: &[usize], rect: Rect) -> Vec<usize> {
        named
            .iter()
            .copied()
            .filter(|&i| geom::centre_in(self.line(i).rect(), rect, 0.0))
            .collect()
    }

    fn house(&self, i: usize) -> bool {
        self.sheet.house.contains(stem(&self.line(i).fam))
    }

    /// Is there the paper's own small type right under or beside this picture?
    fn captioned(&self, rect: Rect) -> bool {
        let profile = self.sheet.profile;
        // type beside this picture that is another picture's caption, or lies beyond a ruled line
        let elsewhere = |l: &Line| {
            self.sheet.images.iter().any(|&i| {
                i != rect
                    && geom::x_overlap(l.rect(), i) > 0.5 * l.w()
                    && -6.0 <= l.y - i[3]
                    && l.y - i[3] <= 30.0
            }) || self.vrules.iter().any(|&v| {
                py::min(l.x2, rect[2]) - 2.0 <= v[0]
                    && v[0] <= py::max(l.x, rect[0]) + 2.0
                    && geom::y_overlap(v, l.rect()) > 0.0
            })
        };
        self.sheet.named.iter().any(|&i| {
            let l = self.line(i);
            if !self.house(i) || l.size as f64 > profile.body_sizes.1 + 1.0 {
                return false;
            }
            let named =
                profile.is_caption_face(&l.fam, l.size) || profile.is_credit_face(&l.fam, l.size);
            let under = geom::x_overlap(l.rect(), rect) > 20.0
                && -6.0 <= l.y - rect[3]
                && l.y - rect[3] <= if named { 45.0 } else { 28.0 };
            let aside = py::max(l.x - rect[2], rect[0] - l.x2);
            let beside =
                named && geom::y_overlap(l.rect(), rect) > 5.0 && (-5.0..=40.0).contains(&aside);
            under || (beside && !elsewhere(l))
        })
    }

    /// Signs that a picture belongs to the paper's own pages: a photo credit at its edge, level or sideways, or a
    /// headline set close over or under it with no ruled line between.
    fn editorial(&self, rect: Rect, named: &[usize]) -> bool {
        let profile = self.sheet.profile;
        let ruled = |top: f64, bottom: f64| {
            self.hrules.iter().any(|&h| {
                top + 2.0 < h[1]
                    && h[1] < bottom - 4.0
                    && geom::x_overlap(h, rect) > 0.5 * (rect[2] - rect[0])
            })
        };
        let sideways = self.sheet.page.vertical.iter().any(|v| {
            let edge = v.rect;
            super::is_credit_text(&v.text)
                && geom::y_overlap(edge, rect) > 0.0
                && [
                    (edge[2] - rect[0]).abs(),
                    (edge[0] - rect[2]).abs(),
                    (edge[0] - rect[0]).abs(),
                    (edge[2] - rect[2]).abs(),
                ]
                .into_iter()
                .reduce(py::min)
                .is_some_and(|near| near <= 22.0)
        });
        if sideways {
            return true;
        }
        named.iter().any(|&i| {
            let l = self.line(i);
            if geom::x_overlap(l.rect(), rect) <= 0.5 * l.w() {
                return false;
            }
            let credit = profile.is_credit_face(&l.fam, l.size)
                || ((l.size as f64) < profile.body_sizes.0 && super::is_credit_text(&l.text));
            let (under, over) = (l.y - rect[3], rect[1] - l.y2);
            if credit && ((-25.0..=45.0).contains(&under) || (-5.0..=20.0).contains(&over)) {
                return true;
            }
            l.size as f64 >= profile.head_min
                && profile.head.is_match(&l.fam)
                && py::length(&l.text) > 3
                && (((-5.0..=100.0).contains(&under) && !ruled(rect[3], l.y))
                    || ((-5.0..=100.0).contains(&over) && !ruled(l.y2, rect[1])))
        })
    }

    /// Advertisements drawn whole, their lettering as outlines or pixels: printed boxes and pictures with no live
    /// text, in a band of the page that has none either, or boxes that are mostly picture or drawing.
    fn artwork(&self) -> Vec<Rect> {
        let (page, named, total) = (self.sheet.page, self.sheet.named, self.total());
        let sizable = |b: Rect| 0.01 * total <= geom::area(b) && geom::area(b) < 0.85 * total;
        let drawn: Vec<Rect> = page.shapes.iter().map(|s| s.rect).collect();
        let frames: Vec<Rect> = drawn
            .iter()
            .copied()
            .filter(|&b| b[2] - b[0] > 110.0 && b[3] - b[1] > 60.0 && sizable(b))
            .collect();
        let pictures: Vec<Rect> = self
            .sheet
            .images
            .iter()
            .copied()
            .filter(|&i| sizable(i))
            .collect();
        if frames.is_empty() && pictures.is_empty() {
            return Vec::new();
        }
        let silent =
            |rect: Rect, most: usize| chars(self.sheet.lines, &self.inside(named, rect)) <= most;
        let spoken_for = |rect: Rect| {
            self.captioned(rect)
                || self.editorial(rect, named)
                || (page.num == 1 && rect[3] < 0.2 * page.height)
        };

        // the bands between the rules that cross the page: a silent one under (or over) a page of stories is sold
        // space
        let mut cuts: Vec<f64> = vec![0.0, page.height];
        cuts.extend(
            self.hrules
                .iter()
                .filter(|h| h[2] - h[0] > 0.8 * page.width)
                .map(|h| h[1]),
        );
        cuts.sort_by(|a, b| py::order(*a, *b));
        cuts.dedup();
        let told = chars(self.sheet.lines, named) > 1000;
        let quiet: Vec<Rect> = cuts
            .windows(2)
            .filter(|w| {
                let (a, b) = (w[0], w[1]);
                0.12 * page.height < b - a
                    && b - a < 0.75 * page.height
                    && silent([0.0, a, page.width, b], 40)
                    && told
            })
            .map(|w| [0.0, w[0], page.width, w[1]])
            .collect();

        let mut found = Vec::new();
        for &rect in frames.iter().chain(&pictures) {
            if quiet.iter().any(|&q| geom::centre_in(rect, q, 0.0)) {
                if !spoken_for(rect) {
                    found.push(rect);
                }
            } else if frames.contains(&rect)
                && geom::area(rect) >= 0.015 * total
                && silent(rect, 25)
            {
                // a frame that is only the picture's own edge says nothing: there must be more to the box than that
                let inside: Vec<Rect> = self
                    .sheet
                    .images
                    .iter()
                    .copied()
                    .filter(|&i| {
                        geom::centre_in(i, rect, 0.0)
                            && 0.2 * geom::area(rect) < geom::area(i)
                            && geom::area(i) < 0.8 * geom::area(rect)
                    })
                    .collect();
                let paths = drawn
                    .iter()
                    .filter(|&&p| geom::centre_in(p, rect, 0.0))
                    .count();
                let looked = if inside.is_empty() {
                    vec![rect]
                } else {
                    inside.clone()
                };
                if (!inside.is_empty() || paths >= 300) && !looked.into_iter().any(spoken_for) {
                    found.push(rect);
                }
            }
        }
        found
    }

    /// Whether the box holds notices.
    fn listed(&self, rect: Rect) -> bool {
        let held = self
            .sheet
            .notices
            .iter()
            .filter(|&&i| geom::centre_in(self.line(i).rect(), rect, 0.0));
        held.count() >= 3
    }

    fn masthead(&self, rect: Rect) -> bool {
        self.sheet.page.num == 1 && rect[3] < 0.17 * self.sheet.page.height
    }

    /// Is the box an advertisement? `own` and `foreign` are the lines in the paper's type and in other type.
    fn judge(&self, rect: Rect, need_type: bool, own: &[usize], foreign: &[usize]) -> bool {
        let (profile, total) = (self.sheet.profile, self.total());
        if geom::area(rect) < 0.03 * total
            || self.listed(rect)
            || reading(
                self.sheet.lines,
                &self.inside(self.sheet.named, rect),
                profile,
                self.sheet.colw,
            )
        {
            return false;
        }
        let mine = self.inside(own, rect);
        let other = self.inside(foreign, rect);
        let (a, b) = (
            chars(self.sheet.lines, &mine),
            chars(self.sheet.lines, &other),
        );
        let told = mine.iter().filter(|&&i| {
            let l = self.line(i);
            is_story(l, profile) && l.w() > 100.0
        });
        if a as f64 > py::max(40.0, 0.12 * (a + b) as f64) || told.count() > 3 {
            return false;
        }
        let (digits, characters) = other
            .iter()
            .flat_map(|&i| self.line(i).text.chars())
            .fold((0usize, 0usize), |(d, n), c| {
                (d + usize::from(py::is_digit(c)), n + 1)
            });
        if characters > 0 && digits as f64 > 0.3 * characters as f64 {
            return false; // listings and tables
        }
        if b >= 25 {
            return true;
        }
        let pictures: Vec<Rect> = self
            .sheet
            .images
            .iter()
            .copied()
            .filter(|&i| geom::centre_in(i, rect, 0.0) && geom::area(i) > 0.02 * total)
            .collect();
        !need_type
            && !pictures.is_empty()
            && a == 0
            && geom::area(rect) > 0.1 * total
            && !self.masthead(rect)
            && !pictures
                .iter()
                .any(|&i| self.captioned(i) || self.editorial(i, own))
    }

    fn run(&self) -> Vec<Rect> {
        let (page, images, named, total) = (
            self.sheet.page,
            self.sheet.images,
            self.sheet.named,
            self.total(),
        );
        let foreign: Vec<usize> = named
            .iter()
            .copied()
            .filter(|&i| !self.house(i) && py::length(&self.line(i).text) > 1)
            .collect();
        let own: Vec<usize> = named.iter().copied().filter(|&i| self.house(i)).collect();
        let judge = |rect, need_type| self.judge(rect, need_type, &own, &foreign);

        let mut found = self.artwork();
        // a printed box, or a tinted panel, holding only other people's type
        for shape in &page.shapes {
            let rect = shape.rect;
            if rect[2] - rect[0] > 110.0
                && rect[3] - rect[1] > 110.0
                && geom::area(rect) < 0.85 * total
                && judge(rect, true)
            {
                found.push(rect);
            }
        }
        // a reusable form of its own
        let mut forms: IndexMap<u64, Vec<usize>> = IndexMap::new();
        for &i in named {
            if let Some(obj) = self.line(i).obj {
                if obj.form != 0 {
                    forms.entry(obj.form).or_default().push(i);
                }
            }
        }
        if forms.len() > 1 {
            let mut members: Vec<&Vec<usize>> = forms.values().collect();
            members.sort_by_key(|m| m.len());
            for held in &members[..members.len() - 1] {
                let Some(rect) = geom::union(held.iter().map(|&i| self.line(i).rect())) else {
                    continue;
                };
                if geom::area(rect) < 0.7 * total && judge(rect, true) {
                    found.push(rect);
                }
            }
        }
        // pictures and foreign type that lie together
        let mut seeds: Vec<Rect> = images
            .iter()
            .copied()
            .filter(|&i| {
                geom::area(i) > 0.004 * total && !(geom::area(i) < 0.3 * total && self.captioned(i))
            })
            .collect();
        seeds.extend(foreign.iter().map(|&i| self.line(i).rect()));
        for members in geom::clusters(&seeds, 16.0) {
            let group: Vec<Rect> = members.iter().map(|&i| seeds[i]).collect();
            let Some(rect) = geom::union(group.iter().copied()) else {
                continue;
            };
            // things set close may still go round a column of notices: then take them only where they touch
            let parts: Vec<Rect> = if self.listed(rect) {
                geom::clusters(&group, 2.0)
                    .into_iter()
                    .filter_map(|c| geom::union(c.into_iter().map(|i| group[i])))
                    .collect()
            } else {
                vec![rect]
            };
            found.extend(parts.into_iter().filter(|&p| judge(p, false)));
        }
        // a banner as wide as the page, or a very large picture, that the paper says nothing about
        for &i in images {
            let wide = i[2] - i[0] > 0.72 * page.width && geom::area(i) > 0.035 * total;
            let large = i[2] - i[0] > 0.3 * page.width
                && 0.15 * total < geom::area(i)
                && geom::area(i) < 0.8 * total;
            if (wide || large)
                && !self.captioned(i)
                && !own
                    .iter()
                    .any(|&l| geom::centre_in(self.line(l).rect(), i, 0.0))
                && !self.masthead(i)
                && !self.editorial(i, &own)
            {
                found.push(i);
            }
        }
        self.grow(&mut found);
        one_each(found)
    }

    /// The rest of an advertisement: panels and pictures set tight against it.
    fn grow(&self, found: &mut [Rect]) {
        let (page, total) = (self.sheet.page, self.total());
        let mut panels: Vec<Rect> = self.sheet.images.to_vec();
        panels.extend(page.shapes.iter().filter_map(|s| {
            let r = s.rect;
            (!s.stroke && r[2] - r[0] > 100.0 && r[3] - r[1] > 40.0).then_some(r)
        }));
        let story: Vec<usize> = self
            .sheet
            .named
            .iter()
            .copied()
            .filter(|&i| is_story(self.line(i), self.sheet.profile))
            .collect();
        let mut grew = true;
        while grew {
            grew = false;
            for slot in found.iter_mut() {
                let mut a = *slot;
                for &p in &panels {
                    if geom::overlap(p, a) >= 0.98 * geom::area(p) || geom::area(p) > 0.7 * total {
                        continue;
                    }
                    if geom::x_overlap(p, a) < 0.92 * py::max(p[2] - p[0], a[2] - a[0])
                        || geom::distance(p, a) > 6.0
                    {
                        continue;
                    }
                    let Some(joined) = geom::union([a, p]) else {
                        continue;
                    };
                    if self.inside(&story, joined).len() > 3 {
                        continue;
                    }
                    a = joined;
                    *slot = joined;
                    grew = true;
                }
            }
        }
    }
}

/// One box for each advertisement: those that overlap are joined, the joined box going to the end.
fn one_each(mut found: Vec<Rect>) -> Vec<Rect> {
    loop {
        let Some(group) = geom::clusters(&found, -4.0)
            .into_iter()
            .find(|g| g.len() > 1)
        else {
            return found;
        };
        let Some(joined) = geom::union(group.iter().map(|&i| found[i])) else {
            return found;
        };
        let mut at = 0;
        found.retain(|_| {
            at += 1;
            !group.contains(&(at - 1))
        });
        found.push(joined);
    }
}

/// Are there columns of running text here: two or more long stacks of lines at text size and at least a column's
/// width? Pages of notices and obituaries are set so, in a face of their own; classified columns are narrower.
fn reading(lines: &[Line], named: &[usize], profile: &Profile, colw: f64) -> bool {
    let mut stacks: IndexMap<i64, usize> = IndexMap::new();
    for l in named.iter().map(|&i| &lines[i]) {
        if l.size as f64 <= profile.body_sizes.1 && l.w() >= 0.95 * colw {
            *stacks
                .entry((l.x / 8.0).round_ties_even() as i64)
                .or_default() += 1;
        }
    }
    stacks.values().filter(|&&n| n >= 15).count() >= 2
}

/// The boxes of the advertisements on a page.
pub fn advertisements(sheet: Sheet<'_>) -> Vec<Rect> {
    let (hrules, vrules) = group::rules(&sheet.page.shapes, &[]);
    Search {
        sheet,
        hrules,
        vrules,
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Run, Shape, Vertical};
    use crate::lines::build;
    use crate::lines::tests::{profile, run};
    use crate::media::{house_families, merged_images};

    const PICTURE: Rect = [100.0, 800.0, 700.0, 1400.0];

    fn ad_profile() -> Profile {
        Profile::parse(
            "body = '^House-Text$'\nbody_sizes = [14, 14]\nhead = '^House-Head$'\nhead_min = 20\n\
             caption_credit = ['^House-Credit$', 10, 11]\n",
            "test",
        )
        .unwrap()
    }

    fn prose(x: f64, y: f64, rows: u32, order: usize) -> Vec<Run> {
        (0..rows)
            .map(|i| {
                let text = format!("plain words of line {i} run on and");
                let mut r = run(x, y + 16.0 * f64::from(i), &text, 170.0);
                (r.fam, r.order) = ("House-Text".into(), order + i as usize);
                r
            })
            .collect()
    }

    fn sheet(runs: Vec<Run>, images: Vec<Rect>, shapes: Vec<Shape>) -> Page {
        Page {
            num: 2,
            width: 1200.0,
            height: 2300.0,
            crop: [0.0, 0.0, 1200.0, 2300.0],
            runs,
            images,
            shapes,
            objects: Default::default(),
            vertical: Vec::new(),
        }
    }

    fn found(page: &Page, profile: &Profile, house: &BTreeSet<String>) -> Vec<Rect> {
        let lines = build(&page.runs, profile, 170.0, &[]);
        let named: Vec<usize> = (0..lines.len()).collect();
        let images = merged_images(page);
        advertisements(Sheet {
            page,
            lines: &lines,
            named: &named,
            images: &images,
            profile,
            house,
            colw: 170.0,
            notices: &HashSet::new(),
        })
    }

    /// The advertisements on a page of stories with a picture, and what else is put there.
    fn around_a_picture(extra: Vec<Run>, vertical: Vec<Vertical>) -> usize {
        let mut runs = prose(800.0, 100.0, 20, 0);
        runs.extend(extra);
        let mut page = sheet(runs, vec![PICTURE], Vec::new());
        page.vertical = vertical;
        let prof = ad_profile();
        let house = house_families(std::slice::from_ref(&page), &prof);
        found(&page, &prof, &house).len()
    }

    #[test]
    fn a_large_picture_the_paper_says_nothing_about_is_sold_space() {
        assert_eq!(around_a_picture(Vec::new(), Vec::new()), 1);
    }

    #[test]
    fn a_credit_level_or_sideways_makes_it_editorial() {
        let mut credit = run(560.0, 1403.0, "PAT DOE/AGENCY", 130.0);
        (credit.fam, credit.size, credit.h) = ("House-Credit".into(), 10, 12.0);
        assert_eq!(around_a_picture(vec![credit], Vec::new()), 0);
        let side = Vertical {
            rect: [702.0, 1200.0, 712.0, 1398.0],
            text: "PAT DOE/AGENCY".into(),
        };
        assert_eq!(around_a_picture(Vec::new(), vec![side]), 0);
    }

    #[test]
    fn a_silent_box_under_the_stories_is_sold_space() {
        let shape = |rect| Shape { rect, stroke: true };
        let mut runs = prose(40.0, 100.0, 40, 0);
        runs.extend(prose(250.0, 100.0, 40, 100));
        let page = sheet(
            runs,
            Vec::new(),
            vec![
                shape([20.0, 1500.0, 1180.0, 1502.0]),
                shape([100.0, 1600.0, 500.0, 1900.0]),
            ],
        );
        let house = ["House".to_owned()].into();
        assert_eq!(
            found(&page, &ad_profile(), &house),
            [[100.0, 1600.0, 500.0, 1900.0]]
        );
    }

    #[test]
    fn a_page_of_telephone_numbers_without_story_text_is_classified() {
        let small = |x: f64, y: f64, text: &str| {
            let mut r = run(x, y, text, 120.0);
            (r.fam, r.size, r.h) = ("Small".into(), 9, 11.0);
            r
        };
        let mut runs: Vec<Run> = (0..14)
            .map(|i| {
                let text = format!("Flat to let, call 98765{i:05}");
                small(0.0, 16.0 * f64::from(i), &text)
            })
            .collect();
        let prof = profile();
        let listed = build(&runs, &prof, 170.0, &[]);
        let every = |n: usize| (0..n).collect::<Vec<_>>();
        assert!(classified(&listed, &every(listed.len()), &prof));
        let mut told = runs.clone();
        told.extend((0..5).map(|i| {
            run(
                0.0,
                300.0 + 16.0 * f64::from(i),
                "a long line of the story told on this page",
                170.0,
            )
        }));
        let told = build(&told, &prof, 170.0, &[]);
        assert!(!classified(&told, &every(told.len()), &prof));
        runs.extend(
            (0..14).map(|i| small(130.0, 16.0 * f64::from(i), "another column of the listings")),
        );
        let two = build(&runs, &prof, 170.0, &[[125.0, 0.0, 125.0, 300.0]]);
        let spans: Vec<(f64, f64)> = columns_in([0.0, 0.0, 250.0, 224.0], &two, &every(two.len()))
            .iter()
            .map(|c| (c[0], c[2]))
            .collect();
        assert_eq!(spans, [(0.0, 120.0), (130.0, 250.0)]);
    }

    #[test]
    fn boxes_that_overlap_are_one_advertisement() {
        let found = one_each(vec![
            [0.0, 0.0, 100.0, 100.0],
            [500.0, 0.0, 600.0, 100.0],
            [50.0, 50.0, 150.0, 150.0],
        ]);
        assert_eq!(
            found,
            [[500.0, 0.0, 600.0, 100.0], [0.0, 0.0, 150.0, 150.0]]
        );
    }
}
