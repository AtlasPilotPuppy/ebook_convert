//! The articles of a page: its stories with their pointers, the digest items, the pictures, and what is left over.

use std::collections::HashSet;

use indexmap::IndexMap;

use super::kinds::is_jump_head;
use super::pictures::{set_into, Gallery};
use super::reading::{bounds, Pictured, Reading};
use super::stories::Told;
use super::{Article, Block, BlockKind, Image, Paragraph};
use crate::briefs::Brief;
use crate::geom;
use crate::group::{self, Byline, Frame, Heading, Story};
use crate::jumps::{self, Direction, Pointer};
use crate::lines::{stack, text_of, Line};
use crate::media::Captions;
use crate::notices::Notice;
use crate::profile::Profile;
use crate::py;

/// The notices of a page become stories of their own, their names the headlines.
pub(super) fn add_notices(
    lines: &[Line],
    listed: &[Notice],
    headings: &mut Vec<Heading>,
    stories: &mut Vec<Story>,
) {
    for notice in listed {
        let name = &lines[notice.name];
        let frames = notice
            .columns
            .iter()
            .filter(|c| !c.is_empty())
            .map(|c| Frame::new(lines, c.clone()))
            .collect();
        stories.push(Story {
            head: Some(headings.len()),
            frames,
        });
        headings.push(Heading {
            lines: vec![notice.name],
            rect: name.rect(),
            text: name.text.clone(),
            size: name.size,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: name.y2,
            opens: false,
        });
    }
    group::sort_stories(stories);
}

/// Which story does each pointer belong to?
pub(super) fn give_pointers(
    lines: &[Line],
    headings: &[Heading],
    pointers: &[(Pointer, usize)],
    stories: &mut [Told],
) {
    for (pointer, at) in pointers {
        let line = &lines[*at];
        let out = pointer.direction == Direction::Out;
        let stayed = !pointer.left.is_empty();
        let mut best: Option<(f64, usize)> = None;
        for (n, told) in stories.iter().enumerate() {
            let story = &told.story;
            if stayed && story.frames.iter().any(|f| f.lines.contains(at)) {
                best = Some((0.0, n));
                break;
            }
            let head = story.head.filter(|_| !out).map(|h| headings[h].rect);
            for b in story.frames.iter().map(|f| f.rect()).chain(head) {
                if geom::x_overlap(b, line.rect()) <= 0.3 * line.w() {
                    continue;
                }
                let gap = if out { line.y - b[3] } else { b[1] - line.y2 };
                if -2.0 * line.h() <= gap
                    && gap <= if out { 90.0 } else { 220.0 }
                    && best.is_none_or(|(least, _)| gap.abs() < least)
                {
                    best = Some((gap.abs(), n));
                }
            }
        }
        if let Some((_, n)) = best {
            let said = Some((pointer.target.clone(), line.text.clone()));
            if out {
                stories[n].out = said;
            } else {
                stories[n].into = said;
            }
        }
    }
}

/// The articles of a page being put together.
pub(super) struct Writing<'a, 'p> {
    pub reading: Reading<'a>,
    pub pictured: &'p Pictured,
    pub headings: Vec<Heading>,
    /// How many headlines there were before any was adopted.
    pub listed: usize,
    pub stories: Vec<Told>,
    pub section: String,
    /// Each story's paragraphs, and its lines with the paragraph each is in.
    pub paragraphs: Vec<Vec<Paragraph>>,
    pub placed: Vec<Vec<(usize, usize)>>,
    pub articles: Vec<Article>,
}

impl Writing<'_, '_> {
    fn article(&self) -> Article {
        Article {
            page: self.reading.page.num,
            section: self.section.clone(),
            ..Article::default()
        }
    }

    /// An article for each story kept, with its blocks.
    pub(super) fn stories(&mut self, bylines: &[Byline]) {
        for n in 0..self.stories.len() {
            let mut a = self.article();
            a.paragraphs = self.paragraphs[n].clone();
            let at = Some(self.articles.len());
            let told = &self.stories[n];
            let story = &told.story;
            let head = story.head.map(|h| &self.headings[h]);
            let lines = &self.reading.lines;
            let (profile, colw) = (self.reading.profile, self.reading.colw);
            let Some(first) = story.frames.first() else {
                continue;
            };
            a.face = first
                .lines
                .first()
                .map(|&i| (lines[i].fam.clone(), lines[i].size));
            match head {
                // a small bold title straight over the column: the word a jump head is known by
                None => {
                    a.label = self
                        .reading
                        .named
                        .iter()
                        .map(|&i| &lines[i])
                        .filter(|l| {
                            let gap = first.y - l.y2;
                            l.bold()
                                && py::split(&l.text).count() <= 6
                                && l.w() <= 1.1 * colw
                                && (l.x - first.x).abs() <= 0.3 * colw
                                && -3.0 <= gap
                                && gap <= 1.5 * l.h()
                        })
                        .map(|l| l.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                Some(head) => {
                    if head.lines.iter().all(|&i| is_jump_head(&lines[i], profile)) {
                        a.label.clone_from(&head.text);
                    }
                }
            }
            let mut signs: Vec<Byline> = head.map(|h| h.bylines.clone()).unwrap_or_default();
            for b in bylines {
                // a byline just over the story's first column
                let gap = first.y - b.rect[3];
                let over =
                    (b.rect[0] - first.x).abs() < 0.5 * colw && (-5.0..=110.0).contains(&gap);
                if signs.iter().any(|s| s.lines == b.lines) || !(over || set_into(b.rect, story)) {
                    continue;
                }
                let anothers = self.stories.iter().enumerate().any(|(t, other)| {
                    t != n
                        && other.story.head.is_some_and(|h| {
                            self.headings[h].bylines.iter().any(|s| s.lines == b.lines)
                        })
                });
                if !anothers {
                    signs.push(b.clone());
                }
            }
            let mut blocks = Vec::new();
            if let Some(head) = head {
                a.headline.clone_from(&head.text);
                blocks.push((BlockKind::Headline, head.rect, head.text.clone()));
                for deck in &head.decks {
                    let said = text_of(lines, deck);
                    if let Some(rect) = bounds(lines, deck) {
                        blocks.push((BlockKind::Deck, rect, said.clone()));
                    }
                    a.deck.push(said);
                }
            }
            for sign in &signs {
                if a.byline.is_empty() {
                    a.byline.clone_from(&sign.text);
                }
                blocks.push((BlockKind::Byline, sign.rect, sign.text.clone()));
            }
            for f in &story.frames {
                blocks.push((BlockKind::Body, f.rect(), text_of(lines, &f.lines)));
            }
            if let Some((target, words)) = &told.out {
                a.continues_to = Some(target.clone());
                a.slug.clone_from(words);
            }
            if let Some((target, words)) = &told.into {
                a.continued_from = Some(target.clone());
                a.slug = format!("{} {words}", a.slug);
            }
            let pointed = [
                (BlockKind::JumpOut, &told.out),
                (BlockKind::JumpIn, &told.into),
            ];
            let pointed: Vec<(BlockKind, String)> = pointed
                .into_iter()
                .filter_map(|(kind, said)| said.as_ref().map(|(_, w)| (kind, w.clone())))
                .collect();
            for (kind, rect, text) in blocks {
                self.reading.block(kind, rect, &text, at);
            }
            for (kind, words) in pointed {
                for b in &mut self.reading.blocks {
                    if b.kind == kind && b.text == words && b.article.is_none() {
                        b.article = at;
                    }
                }
            }
            self.articles.push(a);
        }
        let attributed: HashSet<String> = self
            .reading
            .blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Byline)
            .map(|b| b.text.clone())
            .collect();
        for b in bylines {
            if !attributed.contains(&b.text) {
                self.reading.block(BlockKind::Byline, b.rect, &b.text, None);
            }
        }
    }

    /// The items of the digest columns, each an article.
    pub(super) fn digests(&mut self, digest: Vec<Brief>) {
        for b in digest {
            let mut a = self.article();
            a.paragraphs = vec![Paragraph {
                text: b.text.clone(),
                sub: false,
            }];
            a.digest = b.digest;
            a.continues_to = b
                .target
                .as_deref()
                .filter(|t| !t.is_empty())
                .map(jumps::label);
            a.headline.clone_from(&b.headline);
            let at = Some(self.articles.len());
            // printed inside the item, boxed like any headline
            self.reading
                .block(BlockKind::Headline, b.head_rect, &b.headline, at);
            self.reading.block(BlockKind::Body, b.rect, &b.text, at);
            self.articles.push(a);
        }
    }

    fn gallery(&self) -> Gallery<'_> {
        Gallery {
            lines: &self.reading.lines,
            headings: &self.headings,
            photos: &self.pictured.photos,
            captions: &self.pictured.captions,
            hrules: &self.pictured.hrules,
            vrules: &self.pictured.vrules,
            profile: self.reading.profile,
            colw: self.reading.colw,
        }
    }

    /// Pictures that are items by themselves, then each photograph given to its article. Returns which headline
    /// heads which pictured item.
    pub(super) fn pictures(
        &mut self,
        pointers: &[(Pointer, usize)],
        credits: &Captions,
    ) -> Vec<usize> {
        let headed: HashSet<usize> = self.stories.iter().filter_map(|s| s.story.head).collect();
        let headless: Vec<usize> = (0..self.listed).filter(|h| !headed.contains(h)).collect();
        let gallery = self.gallery();
        let mut items = gallery.picture_items(&headless);
        let rest: Vec<usize> = headless
            .iter()
            .copied()
            .filter(|h| !items.iter().any(|item| item.0 == *h))
            .collect();
        let lone = gallery.lone_pictures(&rest, &self.stories, pointers);
        let others: Vec<_> = lone
            .into_iter()
            .filter(|item| !items.iter().any(|i| i.1 == item.1))
            .collect();
        items.extend(others);

        // photograph to (article, headline)
        let mut pictured: IndexMap<usize, (usize, usize)> = IndexMap::new();
        for (head, photo, target) in items {
            let mut a = self.article();
            a.headline.clone_from(&self.headings[head].text);
            a.continues_to = target;
            let at = self.articles.len();
            let (rect, text) = (self.headings[head].rect, self.headings[head].text.clone());
            self.reading
                .block(BlockKind::Headline, rect, &text, Some(at));
            self.articles.push(a);
            pictured.insert(photo, (at, head));
        }

        let mut told: HashSet<usize> = self
            .stories
            .iter()
            .flat_map(|s| &s.story.frames)
            .flat_map(|f| f.lines.iter().copied())
            .collect();
        told.extend(self.pictured.captions.values().flatten());
        let texts: Vec<String> = self.paragraphs.iter().map(|p| joined(p)).collect();
        let count = self.pictured.photos.len();
        for i in 0..count {
            let photo = self.pictured.photos[i];
            let gallery = self.gallery();
            let cap = gallery.caption(i);
            let caption = text_of(&self.reading.lines, &cap);
            let mut by = credits.get(&i).cloned().unwrap_or_default();
            let lines = &self.reading.lines;
            by.sort_by(|&a, &b| {
                py::order(lines[a].y, lines[b].y).then_with(|| py::order(lines[a].x, lines[b].x))
            });
            let credit = text_of(lines, &by);
            let mut story = None;
            if !self.stories.is_empty() && !pictured.contains_key(&i) {
                let allowed = gallery.enclosed(
                    photo,
                    self.reading.page,
                    &self.reading.named,
                    &self.stories,
                    &told,
                );
                story = gallery.choose_story(
                    photo,
                    &cap,
                    &caption,
                    &self.stories,
                    &texts,
                    allowed.as_deref(),
                );
            }
            let at = pictured.get(&i).map(|&(a, _)| a).or(story);
            self.reading.block(BlockKind::Photo, photo, "", at);
            let Some(at) = at else {
                continue;
            };
            let above = story.and_then(|k| {
                self.placed[k]
                    .iter()
                    .filter(|&&(l, _)| {
                        let l = &self.reading.lines[l];
                        geom::x_overlap(l.rect(), photo) > 0.3 * l.w() && l.y < photo[1]
                    })
                    .map(|&(_, n)| n)
                    .max()
            });
            let article = &mut self.articles[at];
            let after = above.map_or(0, |n| article.paragraphs.len().min(n + 1));
            article.images.push(Image {
                rect: photo,
                caption: caption.clone(),
                credit: credit.clone(),
                after_paragraph: after,
                page: self.reading.page.num,
            });
            for b in &mut self.reading.blocks {
                if matches!(b.kind, BlockKind::Caption | BlockKind::Credit)
                    && b.article.is_none()
                    && (b.text == caption || b.text == credit)
                {
                    b.article = Some(at);
                }
            }
        }
        pictured.values().map(|&(_, head)| head).collect()
    }

    /// Whatever is left is shown too, so that nothing disappears without trace.
    pub(super) fn leftovers(&mut self, body: &[usize], pictured: &[usize]) {
        let mut spoken: HashSet<usize> = HashSet::new();
        for told in &self.stories {
            spoken.extend(
                told.story
                    .frames
                    .iter()
                    .flat_map(|f| f.lines.iter().copied()),
            );
            if let Some(h) = told.story.head {
                spoken.extend(&self.headings[h].lines);
                spoken.extend(self.headings[h].decks.iter().flatten());
            }
        }
        let headed: HashSet<usize> = self.stories.iter().filter_map(|s| s.story.head).collect();
        let unused: Vec<usize> = (0..self.listed)
            .filter(|h| !headed.contains(h) && !pictured.contains(h))
            .collect();
        for &h in &unused {
            let (rect, text) = (self.headings[h].rect, self.headings[h].text.clone());
            self.reading.block(BlockKind::Headline, rect, &text, None);
        }
        for &h in unused.iter().chain(pictured) {
            spoken.extend(&self.headings[h].lines);
        }
        // each line once: `insert` is false for one already seen
        let spare: Vec<usize> = self
            .reading
            .named
            .iter()
            .chain(body)
            .copied()
            .filter(|&i| spoken.insert(i))
            .collect();
        let blocks = stack(&self.reading.lines, &spare, 0.9, |a, b| {
            a.fam == b.fam && a.size.abs_diff(b.size) <= 1
        });
        for block in blocks {
            self.reading.lines_block(BlockKind::Other, &block, None);
        }
    }
}

pub(super) fn joined(paragraphs: &[Paragraph]) -> String {
    paragraphs
        .iter()
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A teaser box only advertises a page inside: its words are shown with the rest of the page, not as a story.
pub(super) fn drop_teasers(articles: &mut Vec<Article>, blocks: &mut [Block], profile: &Profile) {
    // each article's place once the teasers are gone
    let mut places = Vec::with_capacity(articles.len());
    let mut kept = 0;
    for a in articles.iter() {
        let said = a.text();
        if py::length(&said) < 250 && profile.teaser.is_match(&said) {
            places.push(None);
        } else {
            places.push(Some(kept));
            kept += 1;
        }
    }
    for b in blocks {
        let Some(old) = b.article else { continue };
        b.article = places[old];
        if b.article.is_none() && b.kind != BlockKind::Photo {
            b.kind = BlockKind::Other;
        }
    }
    let mut keep = places.iter();
    articles.retain(|_| keep.next().is_some_and(Option::is_some));
}
