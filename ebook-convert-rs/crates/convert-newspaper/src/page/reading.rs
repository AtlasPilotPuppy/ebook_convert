//! The first pass over a page: what is set apart before the story is sorted out (the running head, the pointers,
//! callouts and captions).

use std::collections::HashSet;
use std::sync::LazyLock;

use super::{headings, quotes, Block, BlockKind};
use crate::extract::{Page, Rect, Run};
use crate::faces::{is_banner_at, names_a_section};
use crate::geom;
use crate::jumps::{self, Direction, Pointer};
use crate::layout::Learnt;
use crate::lines::{stack, text_of, Line};
use crate::media::{self, Captions};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

static NUMERAL: LazyLock<Pattern> =
    LazyLock::new(|| Pattern::new(r"\A(?:\d{1,3})\Z").expect("a constant pattern compiles"));
/// The running head of a page of sold notices.
static SOLD_HEAD: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"\bCLASSIFIED\b|(?<!DEATH )\bNOTICES\b").expect("a constant pattern compiles")
});

/// Takes the lines in `gone` out of the list.
pub(super) fn without(named: &mut Vec<usize>, gone: &HashSet<usize>) {
    named.retain(|i| !gone.contains(i));
}

pub(super) fn bounds(lines: &[Line], named: &[usize]) -> Option<Rect> {
    geom::union(named.iter().map(|&i| lines[i].rect()))
}

pub(super) fn centre_in_any(rect: Rect, boxes: &[Rect]) -> bool {
    boxes.iter().any(|&b| geom::centre_in(rect, b, 0.0))
}

/// What the running head and the top of a page say.
#[derive(Default)]
pub(super) struct Head {
    pub folio: Option<String>,
    pub section: Option<String>,
}

/// The page being read.
pub(super) struct Reading<'a> {
    pub page: &'a Page,
    pub profile: &'a Profile,
    pub colw: f64,
    pub lines: Vec<Line>,
    /// The lines still to be accounted for, in order.
    pub named: Vec<usize>,
    pub blocks: Vec<Block>,
}

/// The pictures of a page with their captions and credits.
pub(super) struct Pictured {
    pub photos: Vec<Rect>,
    pub captions: Captions,
    pub hrules: Vec<Rect>,
    pub vrules: Vec<Rect>,
}

impl Reading<'_> {
    pub(super) fn block(
        &mut self,
        kind: BlockKind,
        rect: Rect,
        text: &str,
        article: Option<usize>,
    ) {
        self.blocks.push(Block {
            kind,
            rect,
            text: text.to_owned(),
            article,
            page: self.page.num,
        });
    }

    pub(super) fn line_block(&mut self, kind: BlockKind, at: usize, article: Option<usize>) {
        let line = &self.lines[at];
        let (rect, text) = (line.rect(), line.text.clone());
        self.block(kind, rect, &text, article);
    }

    /// A block of the lines named, with their running text.
    pub(super) fn lines_block(&mut self, kind: BlockKind, named: &[usize], article: Option<usize>) {
        if let Some(rect) = bounds(&self.lines, named) {
            let text = text_of(&self.lines, named);
            self.block(kind, rect, &text, article);
        }
    }

    /// The running head, the page label and the section; the lines that say them are taken out.
    pub(super) fn head(&mut self, learnt: &Learnt, starts: &[usize]) -> (Head, Vec<usize>) {
        let (page, profile) = (self.page, self.profile);
        let zone = if page.num == 1 { 0.02 } else { 0.045 } * page.height;
        let mut running: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                self.lines[i].y2 <= zone && !headings::carried_over(&self.lines, i, profile, starts)
            })
            .collect();
        let top = py::max(zone, 0.055 * page.height);
        // a page number set as a tall numeral in an outer corner starts in the running head and hangs below it
        let numerals: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &self.lines[i];
                l.y <= top
                    && top < l.y2
                    && NUMERAL.is_match(&l.text)
                    && (l.x < 0.1 * page.width || l.x2 > 0.9 * page.width)
            })
            .collect();
        let at_top: Vec<&Line> = self
            .named
            .iter()
            .filter(|&&i| self.lines[i].y2 <= top)
            .chain(&numerals)
            .map(|&i| &self.lines[i])
            .collect();
        let (folio, mut section) = jumps::folio(&at_top, page.width, profile);
        if folio.as_deref().is_some_and(|f| !f.is_empty()) {
            let more: Vec<usize> = numerals
                .iter()
                .copied()
                .filter(|i| !running.contains(i))
                .collect();
            running.extend(more);
        }
        for &i in &running {
            self.line_block(BlockKind::Section, i, None);
        }
        without(&mut self.named, &running.iter().copied().collect());

        let mut titles: Vec<&Run> = page
            .runs
            .iter()
            .filter(|r| learnt.running_heads.contains(&r.fam) && names_a_section(r, page, profile))
            .collect();
        titles.sort_by(|a, b| py::order(a.y, b.y).then_with(|| py::order(a.x, b.x)));
        if let Some(title) = titles.first() {
            section = Some(py::spaced(&title.text).to_uppercase());
            let held: Vec<usize> = self
                .named
                .iter()
                .copied()
                .filter(|&i| self.lines[i].runs.iter().any(|r| r.order == title.order))
                .collect();
            for &i in &held {
                self.line_block(BlockKind::Section, i, None);
            }
            without(&mut self.named, &held.into_iter().collect());
        }
        (Head { folio, section }, running)
    }

    /// The section a banner names, where the running head named none.
    pub(super) fn banner(&mut self, learnt: &Learnt, head: &mut Head) {
        if head.section.as_deref().is_some_and(|s| !s.is_empty()) {
            return;
        }
        let found = self.named.iter().copied().find(|&i| {
            let l = &self.lines[i];
            let across = (l.x, l.w());
            learnt.banners.contains(&l.fam)
                && is_banner_at(
                    &l.text,
                    &l.fam,
                    l.size,
                    across,
                    l.y,
                    self.page,
                    self.profile,
                )
        });
        if let Some(banner) = found {
            head.section = Some(py::spaced(&self.lines[banner].text).to_uppercase());
            self.line_block(BlockKind::Section, banner, None);
            self.named.retain(|&i| i != banner);
        }
    }

    /// The "continued" pointers: a block for each, and the line cut to what else it says.
    pub(super) fn pointers(&mut self) -> Vec<(Pointer, usize)> {
        let mut pointers = Vec::new();
        let mut rest = Vec::new();
        for i in std::mem::take(&mut self.named) {
            let Some(pointer) = jumps::find(&self.lines[i].text, self.profile) else {
                rest.push(i);
                continue;
            };
            let line = &self.lines[i];
            let kind = match pointer.direction {
                Direction::In => BlockKind::JumpIn,
                Direction::Out => BlockKind::JumpOut,
            };
            let rect = if pointer.left.is_empty() {
                line.rect()
            } else {
                [py::max(line.x, line.x2 - 90.0), line.y, line.x2, line.y2]
            };
            let text = line.text.clone();
            self.block(kind, rect, &text, None);
            if !pointer.left.is_empty() {
                self.lines[i].text = pointer.left.clone();
                rest.push(i);
            }
            pointers.push((pointer, i));
        }
        self.named = rest;
        pointers
    }

    /// Callouts, shown apart. Returns the ruled lines without those that frame them.
    pub(super) fn callouts(&mut self, hrules: Vec<Rect>) -> Vec<Rect> {
        let bars = quotes::heavy_bars(&self.page.shapes, self.colw);
        let (found, frames) = quotes::pull_quotes(
            &self.lines,
            &self.named,
            &hrules,
            self.colw,
            self.profile,
            &bars,
        );
        for quote in &found {
            self.lines_block(BlockKind::Other, quote, None);
        }
        without(&mut self.named, &found.into_iter().flatten().collect());
        hrules.into_iter().filter(|h| !frames.contains(h)).collect()
    }

    /// Captions and credits, level and sideways: `(captions, credits)`.
    pub(super) fn captions(&mut self, photos: &[Rect], ads: &[Rect]) -> (Captions, Captions) {
        let (captions, mut credits) =
            media::captions(&self.lines, &self.named, photos, self.profile, self.colw);
        for side in &self.page.vertical {
            let rect = side.rect;
            if centre_in_any(rect, ads) {
                continue;
            }
            let near = photos.iter().enumerate().filter_map(|(n, &p)| {
                let apart = geom::distance(rect, p);
                (geom::y_overlap(rect, p) > 0.0 && apart <= 22.0).then_some((apart, n))
            });
            match py::first_min(near, |a, b| py::order(a.0, b.0)) {
                Some((_, n)) if media::is_credit_text(&side.text) => {
                    credits.entry(n).or_default().push(self.lines.len());
                    self.lines.push(media::side_line(rect, &side.text));
                }
                _ => self.block(BlockKind::Other, rect, &side.text, None),
            }
        }
        for lines in captions.values() {
            for block in stack(&self.lines, lines, 1.0, |_, _| true) {
                self.lines_block(BlockKind::Caption, &block, None);
            }
        }
        for lines in credits.values() {
            self.lines_block(BlockKind::Credit, lines, None);
        }
        let used = captions
            .values()
            .chain(credits.values())
            .flatten()
            .copied()
            .collect();
        without(&mut self.named, &used);
        (captions, credits)
    }
}

/// The lines under the running head of a page that calls itself classified and carries next to no story text.
pub(super) fn sold_page(
    lines: &[Line],
    named: &[usize],
    height: f64,
    profile: &Profile,
) -> Vec<usize> {
    let top = 0.055 * height;
    let called = named
        .iter()
        .any(|&i| lines[i].y2 <= top && SOLD_HEAD.is_match(&lines[i].text));
    if !called {
        return Vec::new();
    }
    let rest: Vec<usize> = named
        .iter()
        .copied()
        .filter(|&i| lines[i].y2 > top)
        .collect();
    let (mut story, mut all) = (0usize, 0usize);
    for &i in &rest {
        let length = py::length(&lines[i].text);
        all += length;
        if lines[i]
            .runs
            .first()
            .is_some_and(|r| crate::lines::body_match(r, profile))
        {
            story += length;
        }
    }
    if (story as f64) < 0.1 * all as f64 {
        rest
    } else {
        Vec::new()
    }
}
