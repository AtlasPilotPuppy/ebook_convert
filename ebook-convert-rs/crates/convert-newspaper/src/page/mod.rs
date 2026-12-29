//! One page read into typed blocks and articles: advertisements, pictures and their captions, the running head,
//! digest items, pointers, callouts, tables, headlines and stories. What is learnt across pages comes in with
//! [`Learnt`]; what spans pages (page labels, section names, joining the parts of a story) is in [`crate::issue`].
//!
//! The page's lines are one `Vec`, changed where they are and named by their place in it.

mod articles;
mod bylines;
mod headings;
mod kinds;
mod pictures;
mod quotes;
mod reading;
mod sorting;
mod stories;

use std::collections::HashSet;

use rayon::prelude::*;

use crate::briefs;
use crate::extract::{Page, Rect, Run};
use crate::geom;
use crate::group::{self, Heading, Story};
use crate::jumps::{self, Direction};
use crate::layout::{self, Learnt, PageLines};
use crate::lines::Line;
use crate::media::{self, Sheet};
use crate::notices;
use crate::profile::Profile;
use crate::{py, Result};

use articles::{add_notices, drop_teasers, give_pointers, joined, Writing};
use reading::{bounds, centre_in_any, sold_page, without, Pictured, Reading};
use sorting::Sorted;
pub use stories::Paragraph;
use stories::Told;

/// What a block of a page is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    /// A headline.
    Headline,
    /// A deck under a headline.
    Deck,
    /// Who a story is by.
    Byline,
    /// A column of story text.
    Body,
    /// What a picture shows.
    Caption,
    /// Who made a picture.
    Credit,
    /// A photograph or illustration.
    Photo,
    /// An advertisement.
    Ad,
    /// A table or graphic.
    Table,
    /// "Continued on page N".
    JumpOut,
    /// "Continued from page N".
    JumpIn,
    /// The running head or the name of a section.
    Section,
    /// Anything else that is printed.
    Other,
}

impl BlockKind {
    /// The name the output formats use.
    pub fn name(self) -> &'static str {
        match self {
            BlockKind::Headline => "headline",
            BlockKind::Deck => "deck",
            BlockKind::Byline => "byline",
            BlockKind::Body => "body",
            BlockKind::Caption => "caption",
            BlockKind::Credit => "credit",
            BlockKind::Photo => "photo",
            BlockKind::Ad => "ad",
            BlockKind::Table => "table",
            BlockKind::JumpOut => "jump_out",
            BlockKind::JumpIn => "jump_in",
            BlockKind::Section => "section",
            BlockKind::Other => "other",
        }
    }
}

/// A typed piece of a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    /// What it is.
    pub kind: BlockKind,
    /// Where it is, in units.
    pub rect: Rect,
    /// What it says.
    pub text: String,
    /// The article it belongs to: its place in the list of articles.
    pub article: Option<usize>,
    /// Page number, from 1.
    pub page: i64,
}

/// A picture of an article.
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    /// Where it is printed.
    pub rect: Rect,
    /// Its caption.
    pub caption: String,
    /// Its credit.
    pub credit: String,
    /// How many paragraphs come before it.
    pub after_paragraph: usize,
    /// Page number, from 1.
    pub page: i64,
}

/// A story, or the part of one that a page holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Article {
    /// Page number, from 1.
    pub page: i64,
    /// The section, as far as the page names one.
    pub section: String,
    /// The headline.
    pub headline: String,
    /// The decks under it.
    pub deck: Vec<String>,
    /// Who it is by.
    pub byline: String,
    /// Its text.
    pub paragraphs: Vec<Paragraph>,
    /// Its pictures.
    pub images: Vec<Image>,
    /// The page label it says it goes on to.
    pub continues_to: Option<String>,
    /// The page label it says it comes from.
    pub continued_from: Option<String>,
    /// The words of its pointer lines, which often name the story.
    pub slug: String,
    /// A small title over a part with no headline, such as a jump keyword.
    pub label: String,
    /// The title of the digest column this short item belongs to.
    pub digest: String,
    /// Family and size its text opens in.
    pub face: Option<(String, i64)>,
}

impl Article {
    /// The paragraphs as one text.
    pub fn text(&self) -> String {
        self.paragraphs
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// What one page holds.
#[derive(Debug, Clone, PartialEq)]
pub struct PageResult {
    /// Page number, from 1.
    pub num: i64,
    /// The page label; here as read off the page, later perhaps counted from a neighbour.
    pub folio: Option<String>,
    /// The section the page names.
    pub section: Option<String>,
    /// Width in units.
    pub width: f64,
    /// Height in units.
    pub height: f64,
    /// Its blocks.
    pub blocks: Vec<Block>,
    /// Its articles.
    pub articles: Vec<Article>,
    /// The runs inside tables, to rebuild their rows.
    pub small: Vec<Run>,
    /// The page label read off the page itself.
    pub printed: Option<String>,
}

#[cfg(test)]
impl PageResult {
    /// A page with nothing on it, for tests.
    pub(crate) fn empty(num: i64) -> Self {
        PageResult {
            num,
            folio: None,
            section: None,
            width: 900.0,
            height: 1200.0,
            blocks: Vec::new(),
            articles: Vec::new(),
            small: Vec::new(),
            printed: None,
        }
    }
}

/// A parsed page, with the headlines and stories it was made from (for the stage dumps).
#[derive(Debug, Clone)]
pub struct ParsedPage {
    /// The blocks and articles.
    pub result: PageResult,
    /// The page's lines as the parse left them.
    pub lines: Vec<Line>,
    /// The headlines: those given to [`group::group`], then those of notices and those adopted.
    pub headings: Vec<Heading>,
    /// How many of them were given to [`group::group`].
    pub given: usize,
    /// What it returned.
    pub grouped: Vec<Story>,
    /// The stories that became articles.
    pub stories: Vec<Story>,
}

/// Parses one page. `set` is what [`layout::page_lines`] built for it.
pub fn parse_page(page: &Page, set: &PageLines, learnt: &Learnt) -> ParsedPage {
    let profile = &set.profile;
    let colw = set.colw;
    let mut r = Reading {
        page,
        profile,
        colw,
        lines: set.lines.clone(),
        named: (0..set.lines.len()).collect(),
        blocks: Vec::new(),
    };

    let sold = media::classified(&r.lines, &r.named, profile);
    let (mut listed, face) = notices::find(&r.lines, &r.named, profile, colw, &set.hrules);
    let mut house = set.house.clone();
    if let Some(face) = face.filter(|_| !listed.is_empty()) {
        // their face is the paper's own on this page, and their lines are spoken for
        house.insert(media::stem(&face).to_owned());
    }
    let noticed: HashSet<usize> = listed
        .iter()
        .flat_map(|n| std::iter::once(&n.name).chain(n.columns.iter().flatten()))
        .copied()
        .collect();
    let ads = media::advertisements(Sheet {
        page,
        lines: &r.lines,
        named: &r.named,
        images: &set.images,
        profile,
        house: &house,
        colw,
        notices: &noticed,
    });
    for &ad in &ads {
        r.block(BlockKind::Ad, ad, "", None);
    }
    listed.retain(|n| !centre_in_any(r.lines[n.name].rect(), &ads));
    let lines = &r.lines;
    r.named.retain(|&i| !centre_in_any(lines[i].rect(), &ads));
    let mut photos = media::photographs(page, &r.lines, &r.named, &set.images, &ads, profile);
    let held: Vec<Rect> = ads.iter().chain(&photos).copied().collect();
    let (hrules, vrules) = group::rules(&page.shapes, &held);
    without(&mut r.named, &noticed);

    // the "continued from" lines
    let starts: Vec<usize> = r
        .named
        .iter()
        .copied()
        .filter(|&i| {
            jumps::find(&r.lines[i].text, profile).is_some_and(|p| p.direction == Direction::In)
        })
        .collect();
    let (mut head, running) = r.head(learnt, &starts);
    let everything: Vec<usize> = running.iter().chain(&r.named).copied().collect();
    let rest = sold_page(&r.lines, &everything, page.height, profile);
    if let Some(rect) = bounds(&r.lines, &rest) {
        // legal and classified notices are sold space, to be left out with the advertisements
        for column in media::columns_in(rect, &r.lines, &rest) {
            r.block(BlockKind::Ad, column, "", None);
        }
        without(&mut r.named, &rest.into_iter().collect());
        photos.clear();
    }
    r.banner(learnt, &mut head);
    let fronts: Vec<usize> = r
        .named
        .iter()
        .copied()
        .filter(|&i| headings::is_from_front(&r.lines[i], profile))
        .collect();
    for &i in &fronts {
        r.line_block(BlockKind::Section, i, None);
    }
    without(&mut r.named, &fronts.into_iter().collect());

    let pointers = r.pointers();
    let (digest, used) = briefs::find(&r.lines, &r.named, profile, colw);
    without(&mut r.named, &used);
    let hrules = r.callouts(hrules);
    let (captions, credits) = r.captions(&photos, &ads);
    let tables = r.tables(sold, &ads, &mut photos);
    let pictured = Pictured {
        photos,
        captions,
        hrules,
        vrules,
    };
    let Sorted {
        body,
        bylines,
        mut headings,
    } = r.sort(&pictured, &starts);

    let mut stories = if body.is_empty() {
        Vec::new()
    } else {
        group::group(
            &r.lines,
            &headings,
            &body,
            colw,
            &pictured.hrules,
            &pictured.vrules,
        )
    };
    let given = headings.len();
    let grouped = stories.clone();
    add_notices(&r.lines, &listed, &mut headings, &mut stories);
    let listed_headings = headings.len();

    let mut stories: Vec<Told> = stories.into_iter().map(Told::from).collect();
    give_pointers(&r.lines, &headings, &pointers, &mut stories);
    stories::carried_columns(&mut stories, &headings, page.height, colw, &pictured.hrules);
    stories::jumped_columns(&mut stories, &headings, colw, &pictured.hrules);
    stories::adopt_headlines(
        &mut stories,
        &mut headings,
        &r.lines,
        &r.named,
        profile,
        colw,
        &pictured.hrules,
    );

    let mut paragraphs = Vec::new();
    let mut placed = Vec::new();
    let mut kept = Vec::new();
    for told in stories {
        let (paras, lines) = stories::story_paragraphs(&r.lines, &told.story);
        let length = py::length(&joined(&paras));
        if length >= 100
            || (told.story.head.is_some() && length >= 25)
            || told.out.is_some()
            || told.into.is_some()
        {
            paragraphs.push(paras);
            placed.push(lines);
            kept.push(told);
        }
    }

    let mut writing = Writing {
        reading: r,
        pictured: &pictured,
        headings,
        listed: listed_headings,
        stories: kept,
        section: head.section.clone().unwrap_or_default(),
        paragraphs,
        placed,
        articles: Vec::new(),
    };
    writing.stories(&bylines);
    writing.digests(digest);
    let heads = writing.pictures(&pointers, &credits);
    writing.leftovers(&body, &heads);
    let Writing {
        reading: mut r,
        headings,
        stories,
        mut articles,
        ..
    } = writing;
    drop_teasers(&mut articles, &mut r.blocks, profile);

    let small = page
        .runs
        .iter()
        .filter(|run| {
            let rect = [run.x, run.y, run.x + run.w, run.y + run.h];
            run.size <= 14 && tables.iter().any(|&t| geom::centre_in(rect, t, 4.0))
        })
        .cloned()
        .collect();
    ParsedPage {
        result: PageResult {
            num: page.num,
            folio: head.folio.clone(),
            section: head.section,
            width: page.width,
            height: page.height,
            blocks: r.blocks,
            articles,
            small,
            printed: head.folio,
        },
        lines: r.lines,
        headings,
        given,
        grouped,
        stories: stories.into_iter().map(|t| t.story).collect(),
    }
}

/// Learns from all the pages, then parses each. The pages are independent of each other and are read in parallel;
/// the result is in the order given.
pub fn parse_pages(
    pages: &[Page],
    profile: &Profile,
) -> Result<(Learnt, Vec<(PageLines, ParsedPage)>)> {
    let learnt = layout::learn(pages, profile)?;
    let parsed = pages
        .par_iter()
        .map(|page| {
            let set = layout::page_lines(page, &learnt)?;
            let parsed = parse_page(page, &set, &learnt);
            Ok((set, parsed))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok((learnt, parsed))
}

#[cfg(test)]
mod tests;
