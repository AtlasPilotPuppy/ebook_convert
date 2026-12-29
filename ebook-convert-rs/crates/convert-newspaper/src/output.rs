//! The parse of an issue as `newspaper/TRUTH_FORMAT.md` writes it: boxes in PDF points from the top-left of the
//! media box, rounded to one decimal. The file quotes the paper: keep it out of the repository.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use serde::Serialize;

use crate::extract::{Rect, K};
use crate::issue::Issue;
use crate::page::BlockKind;
use crate::{Error, Result};

fn points(rect: &Rect) -> [f64; 4] {
    // one decimal as Python's `round` gives it
    rect.map(|v| format!("{:.1}", v / K).parse().unwrap_or(v / K))
}

/// Articles are called `a1`, `a2` and so on.
fn id(place: usize) -> String {
    format!("a{}", place + 1)
}

#[derive(Serialize)]
struct BlockOut<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "box")]
    rect: [f64; 4],
    text: &'a str,
    article: Option<String>,
}

#[derive(Serialize)]
struct PageOut<'a> {
    page: i64,
    printed: Option<&'a str>,
    blocks: Vec<BlockOut<'a>>,
}

#[derive(Serialize)]
struct ImageOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    caption: &'a str,
    credit: &'a str,
    after_paragraph: usize,
}

#[derive(Serialize)]
struct ArticleOut<'a> {
    id: String,
    section: &'a str,
    headline: &'a str,
    deck: &'a [String],
    byline: &'a str,
    paragraphs: Vec<&'a str>,
    images: Vec<ImageOut<'a>>,
    continues_to: Option<&'a str>,
    continued_from: Option<&'a str>,
    joined: bool,
    tail_continues: Option<&'a str>,
    linked_article: Option<String>,
}

#[derive(Serialize)]
struct Stats {
    model: &'static str,
    model_calls: u32,
}

#[derive(Serialize)]
struct IssueOut<'a> {
    pages: Vec<PageOut<'a>>,
    articles: Vec<ArticleOut<'a>>,
    stats: Stats,
}

fn document(issue: &Issue, ads: bool) -> IssueOut<'_> {
    let pages = issue
        .pages
        .values()
        .map(|p| PageOut {
            page: p.num,
            printed: p.printed.as_deref(),
            blocks: p
                .blocks
                .iter()
                .filter(|b| ads || b.kind != BlockKind::Ad)
                .map(|b| BlockOut {
                    kind: b.kind.name(),
                    rect: points(&b.rect),
                    text: &b.text,
                    article: b.article.map(id),
                })
                .collect(),
        })
        .collect();
    let articles = issue
        .articles
        .iter()
        .enumerate()
        .map(|(place, whole)| {
            let a = &whole.article;
            ArticleOut {
                id: id(place),
                section: &a.section,
                headline: &a.headline,
                deck: &a.deck,
                byline: &a.byline,
                paragraphs: a.paragraphs.iter().map(|p| p.text.as_str()).collect(),
                images: a
                    .images
                    .iter()
                    .map(|i| ImageOut {
                        rect: points(&i.rect),
                        caption: &i.caption,
                        credit: &i.credit,
                        after_paragraph: i.after_paragraph,
                    })
                    .collect(),
                continues_to: a.continues_to.as_deref(),
                continued_from: a.continued_from.as_deref(),
                joined: whole.joined,
                tail_continues: whole.tail_continues.as_deref(),
                linked_article: whole.link.map(id),
            }
        })
        .collect();
    IssueOut {
        pages,
        articles,
        // no model tier is built
        stats: Stats {
            model: "none",
            model_calls: 0,
        },
    }
}

/// Writes the parse to `path`; without `ads`, its advertisement blocks are left out.
pub fn write_json(issue: &Issue, path: &Path, ads: bool) -> Result<()> {
    let failed = |e: io::Error| Error::io("write", path, e);
    let mut out = BufWriter::new(File::create(path).map_err(failed)?);
    serde_json::to_writer(&mut out, &document(issue, ads)).map_err(|e| failed(e.into()))?;
    out.flush().map_err(failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::assemble;
    use crate::page::{Article, Block, Image, PageResult, Paragraph};

    #[test]
    fn the_parse_has_the_documented_shape() {
        let mut page = PageResult::empty(1);
        page.blocks = vec![Block {
            kind: BlockKind::Headline,
            rect: [1.5, 3.0, 100.0, 30.075],
            text: "Made up".into(),
            article: Some(0),
            page: 1,
        }];
        page.articles = vec![Article {
            page: 1,
            headline: "Made up".into(),
            paragraphs: vec![Paragraph {
                text: "Words.".into(),
                sub: true,
            }],
            images: vec![Image {
                rect: [0.0; 4],
                caption: "A quay.".into(),
                credit: String::new(),
                after_paragraph: 1,
                page: 1,
            }],
            ..Article::default()
        }];
        let mut advert = page.blocks[0].clone();
        advert.kind = BlockKind::Ad;
        advert.article = None;
        let mut with_ad = page.clone();
        with_ad.blocks.push(advert);
        let issue = assemble("made", [with_ad]);
        assert_eq!(document(&issue, true).pages[0].blocks.len(), 2);
        assert_eq!(document(&issue, false).pages[0].blocks.len(), 1);
        let found = serde_json::to_value(document(&assemble("made", [page]), true)).unwrap();
        assert_eq!(
            found,
            serde_json::json!({
                "pages": [{"page": 1, "printed": null, "blocks": [
                    {"type": "headline", "box": [1.0, 2.0, 66.7, 20.1], "text": "Made up", "article": "a1"}]}],
                "articles": [{"id": "a1", "section": "FRONT PAGE", "headline": "Made up", "deck": [], "byline": "",
                    "paragraphs": ["Words."],
                    "images": [{"box": [0.0, 0.0, 0.0, 0.0], "caption": "A quay.", "credit": "",
                                "after_paragraph": 1}],
                    "continues_to": null, "continued_from": null, "joined": false, "tail_continues": null,
                    "linked_article": null}],
                "stats": {"model": "none", "model_calls": 0}})
        );
    }
}
