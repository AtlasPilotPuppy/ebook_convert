//! Sorting the lines that are left into tables, story text, bylines and headlines.

use std::collections::HashSet;

use super::bylines;
use super::headings::{under_it, Around};
use super::kinds::{self, is_body, is_head, is_jump_head, is_pull, neighbours, DATELINE};
use super::reading::{bounds, centre_in_any, without, Pictured, Reading};
use super::BlockKind;
use crate::extract::Rect;
use crate::group::{self, Byline, Heading};
use crate::lines::{stack, text_of, Line};
use crate::media;

/// The lines of the story, and those that head it.
pub(super) struct Sorted {
    pub body: Vec<usize>,
    pub bylines: Vec<Byline>,
    pub headings: Vec<Heading>,
}

impl Reading<'_> {
    /// Tables are shown apart; the listings of a classified page are advertisements. Returns the tables.
    pub(super) fn tables(&mut self, sold: bool, ads: &[Rect], photos: &mut Vec<Rect>) -> Vec<Rect> {
        let page = self.page;
        let mut tables = media::tables(page, &self.lines, &self.named, ads, photos, self.profile);
        if sold {
            // listings are advertisements, to be left out with the rest of them
            let more = media::classified_ads(page, &self.lines, &self.named, &tables, ads);
            for &ad in &more {
                self.block(BlockKind::Ad, ad, "", None);
            }
            photos.retain(|&p| !centre_in_any(p, &more));
            let lines = &self.lines;
            self.named
                .retain(|&i| !centre_in_any(lines[i].rect(), &more));
            tables.clear();
        }
        for &table in &tables {
            self.block(BlockKind::Table, table, "", None);
        }
        let (lines, profile) = (&self.lines, self.profile);
        self.named.retain(|&i| {
            let l = &lines[i];
            is_head(l, profile) || is_body(l, profile) || !centre_in_any(l.rect(), &tables)
        });
        tables
    }

    /// Sorts the lines left into story text, bylines and headlines.
    pub(super) fn sort(&mut self, pictured: &Pictured, starts: &[usize]) -> Sorted {
        let (profile, colw, page) = (self.profile, self.colw, self.page);
        let lines = &self.lines;
        let mut body: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| is_body(&lines[i], profile) && lines[i].w() <= 2.4 * colw)
            .collect();
        let lede = kinds::ledes(lines, &self.named, &body, profile, &pictured.photos);
        body.extend(&lede);
        let held: HashSet<usize> = lede.into_iter().collect();
        let open: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|i| !held.contains(i))
            .collect();
        let (bylines, signed) = bylines::find_bylines(lines, &open, profile, colw, &body);
        without(&mut self.named, &signed);
        without(&mut body, &signed);

        let story: HashSet<usize> = body.iter().copied().collect();
        let heads: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &lines[i];
                !story.contains(&i)
                    && !is_pull(l, profile)
                    && (is_head(l, profile)
                        || is_jump_head(l, profile)
                        || (l.size as f64 >= profile.head_min
                            && under_it(lines, l.rect(), starts, 1.5 * l.h())))
            })
            .collect();
        let headed: HashSet<usize> = heads.iter().copied().collect();
        let (low, high) = profile.body_sizes;
        let decks: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &lines[i];
                let size = l.size as f64;
                !story.contains(&i)
                    && !headed.contains(&i)
                    && (profile.is_deck_face(&l.fam, l.size)
                        || (profile.head.is_match(&l.fam)
                            && high < size
                            && size < profile.head_min))
            })
            .collect();
        let around = Around {
            lines,
            body: &body,
            bylines: &bylines,
            profile,
            colw,
            page_num: page.num,
            width: page.width,
            height: page.height,
            hrules: &pictured.hrules,
            starts,
        };
        let (mut headings, mut subs) = around.make_headings(&heads, &decks);
        let mut taken: HashSet<usize> = story;
        taken.extend(headed);
        taken.extend(decks);

        // short items set in a bold text face: the lines just over a dateline are a headline of their own
        let loose: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &lines[i];
                let size = l.size as f64;
                !taken.contains(&i)
                    && l.bold()
                    && l.w() <= 1.15 * colw
                    && low <= size
                    && size <= profile.head_min + 4.0
                    && !l.text.ends_with('/')
            })
            .collect();
        for block in stack(lines, &loose, 0.5, |a, b| {
            a.fam == b.fam && a.size == b.size
        }) {
            let Some(&last) = block.last() else { continue };
            let (_, down) = neighbours(lines, last, &body, colw, &pictured.hrules);
            if block.len() <= 4 && down.is_some_and(|d| DATELINE.is_match(&lines[d].text)) {
                if let Some(heading) = plain_heading(lines, &block) {
                    headings.push(heading);
                    taken.extend(block);
                }
            }
        }
        // a second face heads its own columns in its bold companion, a little under the profile's headline size
        let family = |name: &str| name.split('-').next().unwrap_or_default().to_owned();
        let second: HashSet<String> = profile.second_faces.iter().map(|f| family(f)).collect();
        let bold: Vec<usize> = self
            .named
            .iter()
            .copied()
            .filter(|&i| {
                let l = &lines[i];
                let size = l.size as f64;
                !taken.contains(&i)
                    && l.bold()
                    && second.contains(&family(&l.fam))
                    && l.w() <= 1.15 * colw
                    && high + 2.0 <= size
                    && size < profile.head_min
            })
            .collect();
        for block in stack(lines, &bold, 0.5, |a, b| a.fam == b.fam && a.size == b.size) {
            let (Some(&first), Some(&last)) = (block.first(), block.last()) else {
                continue;
            };
            let (up, _) = neighbours(lines, first, &body, colw, &pictured.hrules);
            let (_, down) = neighbours(lines, last, &body, colw, &pictured.hrules);
            let runs_on = down.is_some_and(|d| second.contains(&family(&lines[d].fam)));
            if block.len() <= 4 && runs_on && up.is_none() {
                if let Some(heading) = plain_heading(lines, &block) {
                    headings.push(heading);
                    taken.extend(block);
                }
            }
        }
        // names in other faces and subheadings between lines of a column belong to the story
        for &i in &self.named {
            let l = &lines[i];
            let size = l.size as f64;
            if taken.contains(&i)
                || !(low <= size && size <= profile.head_min + 4.0)
                || l.w() > 1.15 * colw
                || is_pull(l, profile)
            {
                continue;
            }
            let (Some(up), Some(_)) = neighbours(lines, i, &body, colw, &pictured.hrules) else {
                continue;
            };
            if (lines[up].x - l.x).abs() < 0.25 * colw {
                if group::stops(&lines[up].text) && !group::stops(&l.text) && l.w() < 0.9 * colw {
                    subs.push(i);
                } else if size <= high {
                    body.push(i);
                }
                taken.insert(i);
            }
        }
        // a subheading is set as the story's usual text
        let mut sizes: Vec<i64> = body.iter().map(|&i| lines[i].size).collect();
        sizes.sort_unstable();
        let usual = match sizes.len().checked_sub(1) {
            Some(last) => sizes[last / 2],
            None => low as i64,
        };
        for i in subs {
            self.lines[i].sub = true;
            self.lines[i].size = usual;
            body.push(i);
        }
        Sorted {
            body,
            bylines,
            headings,
        }
    }
}

/// A headline of these lines, as large as the first of them.
fn plain_heading(lines: &[Line], block: &[usize]) -> Option<Heading> {
    let rect = bounds(lines, block)?;
    Some(Heading {
        lines: block.to_vec(),
        rect,
        text: text_of(lines, block),
        size: lines[*block.first()?].size,
        decks: Vec::new(),
        bylines: Vec::new(),
        end: rect[3],
        opens: false,
    })
}
