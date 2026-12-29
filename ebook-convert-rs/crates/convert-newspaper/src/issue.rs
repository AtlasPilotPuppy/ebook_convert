//! A whole issue: every page parsed, then what spans pages settled (page labels, section names, and the parts of a
//! story joined or linked).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::extract::{Document, Extractor};
use crate::jumps;
use crate::page::{self, PageResult};
use crate::profile::Profile;
use crate::stitch::{self, IssueArticle};
use crate::Result;

/// The section of the first page of an issue.
const FRONT: &str = "FRONT PAGE";

/// A parsed issue.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    /// The name of the publication's profile.
    pub profile: String,
    /// The pages by number. Their blocks name their article by its place in `articles`; their own lists of articles
    /// are as each page was parsed, under the section it was given.
    pub pages: BTreeMap<i64, PageResult>,
    /// The articles in the order of the pages they open on.
    pub articles: Vec<IssueArticle>,
}

/// Sections carry on until a page names another, but never from one lettered part of the paper into the next.
fn name_sections(pages: &mut BTreeMap<i64, PageResult>) {
    let letters: Vec<String> = pages
        .values()
        .map(|p| jumps::part_letters(p.folio.as_deref().unwrap_or("")))
        .collect();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for letter in &letters {
        *seen.entry(letter).or_default() += 1;
    }
    let mut section = FRONT.to_owned();
    let mut part: Option<&str> = None;
    for (page, letter) in pages.values_mut().zip(&letters) {
        // a label read once or twice is more likely a misreading
        let mine = if letter.is_empty() || seen[letter.as_str()] < 3 {
            part
        } else {
            Some(letter.as_str())
        };
        if page.num > 1 {
            if let Some(named) = page.section.as_deref().filter(|s| !s.is_empty()) {
                section = named.to_owned();
            } else if let Some(new) = mine.filter(|&new| part.is_some_and(|old| old != new)) {
                section = format!("SECTION {new}");
            }
        }
        part = mine;
        page.section = Some(section.clone());
    }
}

/// Does everything that spans pages, for the pages of one issue as [`page::parse_page`] returned them. Of pages
/// with the same number, the last is kept.
pub fn assemble(profile: &str, results: impl IntoIterator<Item = PageResult>) -> Issue {
    let mut pages: BTreeMap<i64, PageResult> = results.into_iter().map(|p| (p.num, p)).collect();
    jumps::settle(&mut pages);
    name_sections(&mut pages);
    let mut articles = Vec::new();
    for (&num, page) in &mut pages {
        let section = page.section.clone().unwrap_or_default();
        for (place, article) in page.articles.iter_mut().enumerate() {
            article.section.clone_from(&section);
            articles.push(IssueArticle {
                article: article.clone(),
                parts: vec![(num, place)],
                ..IssueArticle::default()
            });
        }
    }
    let articles = stitch::stitch(stitch::spreads(articles), &pages);
    let places: HashMap<(i64, usize), usize> = articles
        .iter()
        .enumerate()
        .flat_map(|(i, a)| a.parts.iter().map(move |&part| (part, i)))
        .collect();
    for (&num, page) in &mut pages {
        for block in &mut page.blocks {
            block.article = block
                .article
                .and_then(|local| places.get(&(num, local)).copied());
        }
    }
    Issue {
        profile: profile.to_owned(),
        pages,
        articles,
    }
}

/// Reads and parses an issue. `pages`: the page numbers wanted, from 1; `None` or none at all means every page.
/// What is learnt from "all the pages" is learnt from these only.
pub fn parse(pdf: &Path, profile: &Profile, pages: Option<&[i64]>) -> Result<Issue> {
    let loaded = Document::open(pdf, pages)?.load()?;
    let (_, parsed) = page::parse_pages(&loaded, profile)?;
    Ok(assemble(
        &profile.name,
        parsed.into_iter().map(|(_, p)| p.result),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Article, Block, BlockKind, Paragraph};

    fn page(num: i64, folio: &str, section: &str) -> PageResult {
        let mut page = PageResult::empty(num);
        page.folio = Some(folio.to_owned()).filter(|f| !f.is_empty());
        page.section = Some(section.to_owned()).filter(|s| !s.is_empty());
        page
    }

    fn sections(pages: Vec<PageResult>) -> Vec<String> {
        assemble("made", pages)
            .pages
            .into_values()
            .filter_map(|p| p.section)
            .collect()
    }

    #[test]
    fn a_section_carries_on_to_the_next_lettered_part() {
        let found = sections(vec![
            page(1, "A1", "GARDENS"),
            page(2, "A2", ""),
            page(3, "A3", "ARTS"),
            page(4, "A4", ""),
            page(5, "B1", ""),
            page(6, "B2", ""),
            page(7, "B3", ""),
            // a letter read once is not a new part
            page(8, "Z8", ""),
        ]);
        assert_eq!(
            found,
            [
                "FRONT PAGE",
                "FRONT PAGE",
                "ARTS",
                "ARTS",
                "SECTION B",
                "SECTION B",
                "SECTION B",
                "SECTION B"
            ]
        );
    }

    fn story(num: i64, text: &str) -> Article {
        Article {
            page: num,
            headline: "Harbour plan".into(),
            paragraphs: vec![Paragraph {
                text: text.into(),
                sub: false,
            }],
            ..Article::default()
        }
    }

    fn body(num: i64, article: Option<usize>) -> Block {
        Block {
            kind: BlockKind::Body,
            rect: [0.0; 4],
            text: String::new(),
            article,
            page: num,
        }
    }

    #[test]
    fn blocks_name_the_article_their_part_was_joined_to() {
        let mut first = page(1, "A1", "");
        let mut other = story(1, "Apples were shown.");
        other.headline = "Orchard fair".into();
        first.articles = vec![other, story(1, "The harbour dredging was put to the")];
        first.articles[1].continues_to = Some("A2".into());
        first.blocks = vec![body(1, Some(1)), body(1, Some(0)), body(1, None)];
        let mut second = page(2, "A2", "");
        second.articles = vec![story(2, "harbour board.")];
        second.articles[0].continued_from = Some("A1".into());
        second.blocks = vec![body(2, Some(0))];
        let issue = assemble("made", [first, second]);
        assert_eq!(issue.articles.len(), 2);
        let named: Vec<Option<usize>> = issue
            .pages
            .values()
            .flat_map(|p| p.blocks.iter().map(|b| b.article))
            .collect();
        assert_eq!(named, [Some(1), Some(0), None, Some(1)]);
        assert_eq!(issue.articles[1].article.section, "FRONT PAGE");
    }
}
