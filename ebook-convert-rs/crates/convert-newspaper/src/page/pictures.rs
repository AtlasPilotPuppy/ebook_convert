//! Which story a photograph illustrates, and the headlines that stand over a picture with no story of their own.

use std::collections::{BTreeSet, HashSet};
use std::sync::LazyLock;

use super::stories::Told;
use crate::extract::{Page, Rect};
use crate::geom;
use crate::group::{Heading, Story};
use crate::jumps::{self, Direction, Pointer};
use crate::lines::{text_of, Line};
use crate::media::Captions;
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

static NAME: LazyLock<Pattern> =
    LazyLock::new(|| Pattern::new(r"\b[A-Z][a-z]{3,}\b").expect("a constant pattern compiles"));
static ADDRESS: LazyLock<Pattern> =
    LazyLock::new(|| Pattern::new(r"(?i)\.com\b|www\.").expect("a constant pattern compiles"));

/// The boxes a story takes up: its columns, its headline and its decks.
fn parts(lines: &[Line], headings: &[Heading], story: &Story) -> Vec<Rect> {
    let mut boxes: Vec<Rect> = story.frames.iter().map(|f| f.rect()).collect();
    if let Some(head) = story.head {
        let head = &headings[head];
        boxes.push(head.rect);
        boxes.extend(
            head.decks
                .iter()
                .filter_map(|d| geom::union(d.iter().map(|&i| lines[i].rect()))),
        );
    }
    boxes
}

/// Does a ruled line run between two boxes?
fn divided(a: Rect, b: Rect, hrules: &[Rect], vrules: &[Rect]) -> bool {
    if geom::y_overlap(a, b) <= 0.0 {
        let (top, bottom) = if a[1] < b[1] { (a, b) } else { (b, a) };
        let (left, right) = (py::max(a[0], b[0]), py::min(a[2], b[2]));
        if right > left {
            let mid = (left + right) / 2.0;
            return hrules.iter().any(|h| {
                h[0] <= mid
                    && mid <= h[2]
                    && top[3] - 2.0 <= h[1]
                    && h[1] <= bottom[1] + 2.0
                    && h[2] - h[0] > 0.8 * (right - left)
            });
        }
    }
    if geom::x_overlap(a, b) <= 0.0 {
        let (first, second) = if a[0] < b[0] { (a, b) } else { (b, a) };
        let (low, high) = (py::max(a[1], b[1]), py::min(a[3], b[3]));
        if high > low {
            return vrules.iter().any(|v| {
                first[2] - 2.0 <= v[0]
                    && v[0] <= second[0] + 2.0
                    && py::min(v[3], high) - py::max(v[1], low) > 0.5 * (high - low)
            });
        }
    }
    false
}

/// Is this byline set between two pieces of a story's column, the text running over and under it?
pub(super) fn set_into(rect: Rect, story: &Story) -> bool {
    let column = || {
        story
            .frames
            .iter()
            .filter(|f| geom::x_overlap(f.rect(), rect) > 0.5 * (rect[2] - rect[0]))
    };
    column().any(|f| (-5.0..=60.0).contains(&(rect[1] - f.y2)))
        && column().any(|f| (-5.0..=60.0).contains(&(f.y - rect[3])))
}

/// What a page's pictures are placed by.
pub(super) struct Gallery<'a> {
    pub lines: &'a [Line],
    pub headings: &'a [Heading],
    pub photos: &'a [Rect],
    pub captions: &'a Captions,
    pub hrules: &'a [Rect],
    pub vrules: &'a [Rect],
    pub profile: &'a Profile,
    pub colw: f64,
}

/// A headline that is an item with a picture: `(headline, photograph, page label pointed to)`.
pub(super) type Item = (usize, usize, Option<String>);

impl Gallery<'_> {
    /// The lines of a photograph's caption, top to bottom.
    pub(super) fn caption(&self, photo: usize) -> Vec<usize> {
        let mut found = self.captions.get(&photo).cloned().unwrap_or_default();
        found.sort_by(|&i, &j| {
            py::order(self.lines[i].y, self.lines[j].y)
                .then_with(|| py::order(self.lines[i].x, self.lines[j].x))
        });
        found
    }

    /// A headline over (or under) a photograph whose caption ends in the page of the whole story, with no text of
    /// its own on this page.
    pub(super) fn picture_items(&self, headless: &[usize]) -> Vec<Item> {
        let mut found = Vec::new();
        let mut taken = BTreeSet::new();
        for &h in headless {
            let head = self.headings[h].rect;
            for (i, &photo) in self.photos.iter().enumerate() {
                let caption = self.caption(i);
                if caption.is_empty() || taken.contains(&i) {
                    continue;
                }
                let said = text_of(self.lines, &caption);
                let Some(page) = self.profile.brief_ref.captures(&said) else {
                    continue;
                };
                if geom::x_overlap(head, photo) <= 0.5 * (head[2] - head[0]) {
                    continue;
                }
                let below = caption
                    .iter()
                    .map(|&l| self.lines[l].y2)
                    .fold(photo[3], py::max);
                if !((-5.0..=60.0).contains(&(photo[1] - head[3]))
                    || (-5.0..=60.0).contains(&(head[1] - below)))
                {
                    continue;
                }
                if divided(head, photo, self.hrules, &[]) {
                    continue;
                }
                let target = page.get(1).map_or("", |m| m.as_str());
                found.push((h, i, Some(jumps::label(target))));
                taken.insert(i);
                break;
            }
        }
        found
    }

    /// Is the headline `h`, set over a picture and its caption, the head of columns that are no one's?
    fn has_columns(&self, h: &Heading, photo: Rect, below: f64, stories: &[Told]) -> bool {
        stories.iter().any(|s| {
            s.story
                .head
                .is_none_or(|own| self.headings[own].size as f64 <= 0.6 * h.size as f64)
                && s.story.frames.iter().any(|f| {
                    ((-5.0..=400.0).contains(&(f.y - below))
                        && geom::x_overlap(f.rect(), photo) > 0.3 * self.colw)
                        || (geom::y_overlap(f.rect(), photo) > 40.0
                            && py::max(f.x - photo[2], photo[0] - f.x2) <= 40.0)
                })
        })
    }

    /// A headline set over a photograph and its caption with no story of its own: the picture is the item. The
    /// page label comes from a "story on page N" line under the caption.
    pub(super) fn lone_pictures(
        &self,
        headless: &[usize],
        stories: &[Told],
        pointers: &[(Pointer, usize)],
    ) -> Vec<Item> {
        let mut found = Vec::new();
        let mut taken = BTreeSet::new();
        for &at in headless {
            let h = &self.headings[at];
            for (i, &photo) in self.photos.iter().enumerate() {
                let Some(caption) = self.captions.get(&i).filter(|c| !c.is_empty()) else {
                    continue;
                };
                // smaller type is a kicker or a label, and a web address is the paper advertising itself
                if taken.contains(&i)
                    || !h.decks.is_empty()
                    || !h.bylines.is_empty()
                    || (h.size as f64) < 1.5 * self.profile.head_min
                    || ADDRESS.is_match(&h.text)
                {
                    continue;
                }
                let Some(below) = caption.iter().map(|&l| self.lines[l].y2).reduce(py::max) else {
                    continue;
                };
                let top = caption.iter().map(|&l| self.lines[l].y).reduce(py::min);
                let wide = photo[2] - photo[0];
                if !((-5.0..=45.0).contains(&(photo[1] - h.rect[3]))
                    && geom::x_overlap(h.rect, photo) > 0.7 * (h.rect[2] - h.rect[0])
                    && h.rect[2] - h.rect[0] >= 0.4 * wide
                    && top.is_some_and(|y| y >= photo[3] - 5.0))
                {
                    continue;
                }
                // columns under the caption or beside the picture with no headline, or under nothing but a deck, are
                // its own
                if divided(h.rect, photo, self.hrules, &[])
                    || self.has_columns(h, photo, below, stories)
                {
                    continue;
                }
                let target = pointers.iter().find_map(|(pointer, line)| {
                    let line = &self.lines[*line];
                    let gap = line.y - below;
                    (pointer.direction == Direction::Out
                        && -2.0 * line.h() <= gap
                        && gap <= 40.0
                        && geom::x_overlap(line.rect(), photo) > 0.0)
                        .then(|| pointer.target.clone())
                });
                found.push((at, i, target));
                taken.insert(i);
                break;
            }
        }
        found
    }

    /// A picture in a printed box with text of its own that is no story's (a boxed notice) belongs to no story
    /// outside the box: the stories it may go to, or `None` where no box says.
    pub(super) fn enclosed(
        &self,
        photo: Rect,
        page: &Page,
        named: &[usize],
        stories: &[Told],
        told: &HashSet<usize>,
    ) -> Option<Vec<usize>> {
        let total = page.width * page.height;
        let boxes = page.shapes.iter().filter(|s| {
            s.stroke
                && geom::centre_in(photo, s.rect, 0.0)
                && 2.0 * geom::area(photo) <= geom::area(s.rect)
                && geom::area(s.rect) <= 0.5 * total
        });
        let rect = py::first_min(boxes.map(|s| s.rect), |a, b| {
            py::order(geom::area(*a), geom::area(*b))
        })?;
        let untold: usize = named
            .iter()
            .filter(|i| !told.contains(i) && geom::centre_in(self.lines[**i].rect(), rect, 0.0))
            .map(|&i| py::length(&self.lines[i].text))
            .sum();
        if untold < 200 {
            return None;
        }
        Some(
            stories
                .iter()
                .enumerate()
                .filter(|(_, s)| {
                    parts(self.lines, self.headings, &s.story)
                        .into_iter()
                        .any(|b| geom::centre_in(b, rect, 0.0))
                })
                .map(|(n, _)| n)
                .collect(),
        )
    }

    /// The story a photograph illustrates. `texts`: what each story says; `allowed`: the only ones it may be.
    pub(super) fn choose_story(
        &self,
        photo: Rect,
        caption: &[usize],
        said: &str,
        stories: &[Told],
        texts: &[String],
        allowed: Option<&[usize]>,
    ) -> Option<usize> {
        let held = geom::union(caption.iter().map(|&i| self.lines[i].rect()));
        let whole = geom::union(std::iter::once(photo).chain(held))?;
        let called = names(said);
        let mut best: Option<(f64, usize)> = None;
        for (i, s) in stories.iter().enumerate() {
            if allowed.is_some_and(|a| !a.contains(&i)) {
                continue;
            }
            let boxes = parts(self.lines, self.headings, &s.story);
            let near = py::first_min(boxes.iter().copied(), |a, b| {
                py::order(geom::distance(whole, *a), geom::distance(whole, *b))
            })?;
            let apart = divided(whole, near, self.hrules, self.vrules);
            let mut score = geom::distance(whole, near) + if apart { 400.0 } else { 0.0 };
            let head = s.story.head.map(|h| &self.headings[h]);
            if let Some(head) = head {
                let h = head.rect;
                let gap = py::min((h[1] - whole[3]).abs(), (whole[1] - h[3]).abs());
                if geom::x_overlap(h, photo) > 0.5 * (photo[2] - photo[0])
                    && gap < 140.0
                    && !divided(whole, h, self.hrules, self.vrules)
                {
                    score -= 70.0;
                }
            }
            if geom::union(boxes.iter().copied())
                .is_some_and(|all| geom::centre_in(photo, all, 0.0))
            {
                score -= 80.0;
            }
            let title = head.map_or("", |h| h.text.as_str());
            let shared = called
                .intersection(&names(&format!("{} {title}", texts[i])))
                .count();
            score -= 40.0 * shared.min(3) as f64;
            if best.is_none_or(|(least, _)| score < least) {
                best = Some((score, i));
            }
        }
        best.filter(|&(score, _)| score < 350.0).map(|(_, i)| i)
    }
}

/// The capitalised words of a text, in small letters.
fn names(text: &str) -> HashSet<String> {
    NAME.find_all(text)
        .into_iter()
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Run, Shape};
    use crate::group::{make_frames, Frame};
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn built(runs: &[Run]) -> Vec<Line> {
        build(runs, &profile(), 170.0, &[])
    }

    fn head(rect: Rect, size: i64) -> Heading {
        Heading {
            lines: Vec::new(),
            rect,
            text: "A STORY TOLD IN A PICTURE".into(),
            size,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: rect[3],
            opens: false,
        }
    }

    fn gallery<'a>(
        lines: &'a [Line],
        headings: &'a [Heading],
        photos: &'a [Rect],
        captions: &'a Captions,
        profile: &'a Profile,
    ) -> Gallery<'a> {
        Gallery {
            lines,
            headings,
            photos,
            captions,
            hrules: &[],
            vrules: &[],
            profile,
            colw: 170.0,
        }
    }

    #[test]
    fn a_headline_over_a_captioned_picture_is_an_item_that_points_on() {
        let prof = profile();
        let headings = [head([0.0, 50.0, 300.0, 80.0], 30)];
        let photos = [[0.0, 90.0, 300.0, 300.0]];
        let captions: Captions = [(0, vec![0])].into_iter().collect();
        let pointing = built(&[run(0.0, 305.0, "The scene on Tuesday. A3", 300.0)]);
        let found = gallery(&pointing, &headings, &photos, &captions, &prof).picture_items(&[0]);
        assert_eq!(found, [(0, 0, Some("A3".to_owned()))]);
        let plain = built(&[run(0.0, 305.0, "The scene on Tuesday.", 300.0)]);
        let found = gallery(&plain, &headings, &photos, &captions, &prof).picture_items(&[0]);
        assert!(found.is_empty());
    }

    #[test]
    fn a_captioned_picture_under_its_own_headline_is_an_item() {
        let prof = profile();
        let headings = [head([0.0, 50.0, 400.0, 90.0], 36)];
        let photos = [[0.0, 100.0, 420.0, 400.0]];
        let captions: Captions = [(0, vec![0])].into_iter().collect();
        let lines = built(&[
            run(0.0, 405.0, "The quay at noon.", 300.0),
            run(0.0, 440.0, "words of the story", 170.0),
        ]);
        let found = gallery(&lines, &headings, &photos, &captions, &prof);
        assert_eq!(found.lone_pictures(&[0], &[], &[]), [(0, 0, None)]);
        let below = Story {
            head: None,
            frames: make_frames(&lines, &[1], 170.0, &[], &[]),
        };
        assert!(found.lone_pictures(&[0], &[below.into()], &[]).is_empty());
    }

    #[test]
    fn a_byline_between_two_pieces_of_a_column_belongs_to_the_story() {
        let lines = built(&[
            run(0.0, 100.0, "words of the story", 170.0),
            run(0.0, 200.0, "words of the story", 170.0),
        ]);
        let story = Story {
            head: None,
            frames: vec![Frame::new(&lines, vec![0]), Frame::new(&lines, vec![1])],
        };
        assert!(set_into([20.0, 130.0, 150.0, 185.0], &story));
        assert!(!set_into([20.0, 40.0, 150.0, 80.0], &story));
    }

    #[test]
    fn a_picture_in_a_boxed_notice_stays_out_of_the_story_beside_it() {
        let prof = profile();
        let mut runs: Vec<Run> = (0..12)
            .map(|i| {
                run(
                    520.0,
                    400.0 + 14.0 * f64::from(i),
                    "words of the boxed notice",
                    170.0,
                )
            })
            .collect();
        runs.push(run(0.0, 100.0, "story text", 170.0));
        let lines = built(&runs);
        let story = Story {
            head: None,
            frames: vec![Frame::new(&lines, vec![0])],
        };
        let stories = [Told::from(story)];
        let named: Vec<usize> = (1..lines.len()).collect();
        let mut page = Page {
            num: 2,
            width: 1200.0,
            height: 2300.0,
            crop: [0.0, 0.0, 1200.0, 2300.0],
            runs: Vec::new(),
            images: Vec::new(),
            shapes: vec![Shape {
                rect: [500.0, 150.0, 800.0, 700.0],
                stroke: true,
            }],
            objects: Default::default(),
            vertical: Vec::new(),
        };
        let captions = Captions::new();
        let found = gallery(&lines, &[], &[], &captions, &prof);
        let photo = [520.0, 200.0, 700.0, 380.0];
        let told = HashSet::new();
        assert_eq!(
            found.enclosed(photo, &page, &named, &stories, &told),
            Some(Vec::new())
        );
        page.shapes.clear();
        assert_eq!(found.enclosed(photo, &page, &named, &stories, &told), None);
    }
}
