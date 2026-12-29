//! The parser's stages as plain JSON, to compare with the Python parser (`newspaper/PARITY.md`). The files
//! quote the paper: keep them out of the repository.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufWriter, Write};
use std::path::Path;

use serde::Serialize;

use crate::extract::{Drawn, Page, Rect, Run};
use crate::group::{Frame, Heading, Story};
use crate::layout::{Learnt, PageLines};
use crate::lines::Line;
use crate::page::{Article, Block, PageResult};
use crate::{Error, Result};

const FORMAT: u32 = 1;

/// Four decimals, as the reference writes them.
fn num(value: f64) -> f64 {
    format!("{value:.4}").parse().unwrap_or(value)
}

fn rect(r: &Rect) -> [f64; 4] {
    r.map(num)
}

#[derive(Serialize)]
struct RunOut<'a> {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    fam: &'a str,
    size: i64,
    text: &'a str,
    order: usize,
    bold: bool,
    glue: bool,
}

impl<'a> From<&'a Run> for RunOut<'a> {
    fn from(r: &'a Run) -> Self {
        RunOut {
            x: num(r.x),
            y: num(r.y),
            w: num(r.w),
            h: num(r.h),
            fam: &r.fam,
            size: r.size,
            text: &r.text,
            order: r.order,
            bold: r.bold,
            glue: r.glue,
        }
    }
}

#[derive(Serialize)]
struct VerticalOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    text: &'a str,
}

#[derive(Serialize)]
struct PageOut<'a> {
    page: i64,
    width: f64,
    height: f64,
    crop: [f64; 4],
    runs: Vec<RunOut<'a>>,
    images: Vec<[f64; 4]>,
    shapes: Vec<(f64, f64, f64, f64, &'static str)>,
    vertical: Vec<VerticalOut<'a>>,
    objects: Vec<(usize, u32, u64)>,
}

#[derive(Serialize)]
struct ExtractOut<'a> {
    format: u32,
    stage: &'static str,
    pages: Vec<PageOut<'a>>,
}

fn extract_document(pages: &[Page]) -> ExtractOut<'_> {
    ExtractOut {
        format: FORMAT,
        stage: "extract",
        pages: pages
            .iter()
            .map(|p| PageOut {
                page: p.num,
                width: num(p.width),
                height: num(p.height),
                crop: rect(&p.crop),
                runs: p.runs.iter().map(RunOut::from).collect(),
                images: p.images.iter().map(rect).collect(),
                shapes: p
                    .shapes
                    .iter()
                    .map(|s| {
                        let [x1, y1, x2, y2] = rect(&s.rect);
                        (x1, y1, x2, y2, if s.stroke { "stroke" } else { "fill" })
                    })
                    .collect(),
                vertical: p
                    .vertical
                    .iter()
                    .map(|v| VerticalOut {
                        rect: rect(&v.rect),
                        text: &v.text,
                    })
                    .collect(),
                objects: p
                    .objects
                    .iter()
                    .map(|(&order, drawn)| (order, drawn.text_object, drawn.form))
                    .collect(),
            })
            .collect(),
    }
}

type Faces<'a> = &'a BTreeMap<String, BTreeSet<i64>>;
type Object = Option<(u32, u64)>;

fn object(obj: Option<Drawn>) -> Object {
    obj.map(|d| (d.text_object, d.form))
}

#[derive(Serialize)]
struct LineOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    fam: &'a str,
    size: i64,
    text: &'a str,
    order: usize,
    bold: bool,
    runs: Vec<usize>,
    obj: Object,
}

impl<'a> From<&'a Line> for LineOut<'a> {
    fn from(l: &'a Line) -> Self {
        LineOut {
            rect: rect(&l.rect()),
            fam: &l.fam,
            size: l.size,
            text: &l.text,
            order: l.order,
            bold: l.bold(),
            runs: l.runs.iter().map(|r| r.order).collect(),
            obj: object(l.obj),
        }
    }
}

#[derive(Serialize)]
struct IssueOut<'a> {
    colw: f64,
    house: &'a BTreeSet<String>,
    second_faces: Faces<'a>,
    head_faces: Vec<&'a str>,
    running_heads: &'a BTreeSet<String>,
    banners: &'a BTreeSet<String>,
}

#[derive(Serialize)]
struct LinesPageOut<'a> {
    page: i64,
    colw: f64,
    page_faces: Faces<'a>,
    images: Vec<[f64; 4]>,
    hrules: Vec<[f64; 4]>,
    vrules: Vec<[f64; 4]>,
    lines: Vec<LineOut<'a>>,
}

#[derive(Serialize)]
struct LinesOut<'a> {
    format: u32,
    stage: &'static str,
    issue: IssueOut<'a>,
    pages: Vec<LinesPageOut<'a>>,
}

fn lines_document<'a>(issue: &'a Learnt, pages: &'a [PageLines]) -> LinesOut<'a> {
    let mut head_faces: Vec<&str> = issue.head_faces.iter().map(String::as_str).collect();
    head_faces.sort_unstable();
    let rects = |found: &[Rect]| found.iter().map(rect).collect();
    LinesOut {
        format: FORMAT,
        stage: "lines",
        issue: IssueOut {
            colw: num(issue.colw),
            house: &issue.house,
            second_faces: &issue.second_faces,
            head_faces,
            running_heads: &issue.running_heads,
            banners: &issue.banners,
        },
        pages: pages
            .iter()
            .map(|p| LinesPageOut {
                page: p.num,
                colw: num(p.colw),
                page_faces: &p.page_faces,
                images: rects(&p.images),
                hrules: rects(&p.hrules),
                vrules: rects(&p.vrules),
                lines: p.lines.iter().map(LineOut::from).collect(),
            })
            .collect(),
    }
}

/// A page's headlines and stories, with the lines they name.
#[derive(Debug, Clone, Copy)]
pub struct PageGroups<'a> {
    /// Page number, from 1.
    pub num: i64,
    /// The page's lines.
    pub lines: &'a [Line],
    /// The headlines of the page; a story's `head` is a place in this list.
    pub headings: &'a [Heading],
    /// How many of them were given to [`crate::group::group`].
    pub given: usize,
    /// What it returned.
    pub grouped: &'a [Story],
    /// The stories that become articles.
    pub stories: &'a [Story],
}

#[derive(Serialize)]
struct BylineOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    text: &'a str,
    lines: Vec<usize>,
}

#[derive(Serialize)]
struct HeadingOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    text: &'a str,
    size: i64,
    lines: Vec<usize>,
    decks: Vec<Vec<usize>>,
    bylines: Vec<BylineOut<'a>>,
    end: f64,
    opens: bool,
}

fn orders(lines: &[Line], named: &[usize]) -> Vec<usize> {
    named.iter().map(|&i| lines[i].order).collect()
}

fn heading<'a>(lines: &[Line], h: &'a Heading) -> HeadingOut<'a> {
    HeadingOut {
        rect: rect(&h.rect),
        text: &h.text,
        size: h.size,
        lines: orders(lines, &h.lines),
        decks: h.decks.iter().map(|d| orders(lines, d)).collect(),
        bylines: h
            .bylines
            .iter()
            .map(|b| BylineOut {
                rect: rect(&b.rect),
                text: &b.text,
                lines: orders(lines, &b.lines),
            })
            .collect(),
        end: num(h.end),
        opens: h.opens,
    }
}

#[derive(Serialize)]
struct FrameLineOut<'a> {
    order: usize,
    text: &'a str,
    size: i64,
    sub: bool,
}

#[derive(Serialize)]
struct FrameOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    order: usize,
    obj: Object,
    lines: Vec<FrameLineOut<'a>>,
}

#[derive(Serialize)]
struct StoryOut<'a> {
    head: Option<HeadingOut<'a>>,
    frames: Vec<FrameOut<'a>>,
}

fn frame<'a>(lines: &'a [Line], f: &Frame) -> FrameOut<'a> {
    FrameOut {
        rect: rect(&f.rect()),
        order: f.order,
        obj: object(f.obj),
        lines: f
            .lines
            .iter()
            .map(|&i| {
                let l = &lines[i];
                FrameLineOut {
                    order: l.order,
                    text: &l.text,
                    size: l.size,
                    sub: l.sub,
                }
            })
            .collect(),
    }
}

fn story<'a>(page: &PageGroups<'a>, s: &Story) -> StoryOut<'a> {
    StoryOut {
        head: s.head.map(|i| heading(page.lines, &page.headings[i])),
        frames: s.frames.iter().map(|f| frame(page.lines, f)).collect(),
    }
}

#[derive(Serialize)]
struct GroupsPageOut<'a> {
    page: i64,
    headings: Vec<HeadingOut<'a>>,
    grouped: Vec<StoryOut<'a>>,
    #[serde(rename = "final")]
    stories: Vec<StoryOut<'a>>,
}

#[derive(Serialize)]
struct GroupsOut<'a> {
    format: u32,
    stage: &'static str,
    pages: Vec<GroupsPageOut<'a>>,
}

fn groups_document<'a>(pages: &[PageGroups<'a>]) -> GroupsOut<'a> {
    GroupsOut {
        format: FORMAT,
        stage: "groups",
        pages: pages
            .iter()
            .map(|p| GroupsPageOut {
                page: p.num,
                headings: p.headings[..p.given]
                    .iter()
                    .map(|h| heading(p.lines, h))
                    .collect(),
                grouped: p.grouped.iter().map(|s| story(p, s)).collect(),
                stories: p.stories.iter().map(|s| story(p, s)).collect(),
            })
            .collect(),
    }
}

#[derive(Serialize)]
struct BlockOut<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(rename = "box")]
    rect: [f64; 4],
    text: &'a str,
    article: Option<usize>,
}

impl<'a> From<&'a Block> for BlockOut<'a> {
    fn from(b: &'a Block) -> Self {
        BlockOut {
            kind: b.kind.name(),
            rect: rect(&b.rect),
            text: &b.text,
            article: b.article,
        }
    }
}

#[derive(Serialize)]
struct ImageOut<'a> {
    #[serde(rename = "box")]
    rect: [f64; 4],
    caption: &'a str,
    credit: &'a str,
    after_paragraph: usize,
    page: i64,
}

#[derive(Serialize)]
struct ArticleOut<'a> {
    section: &'a str,
    headline: &'a str,
    deck: &'a [String],
    byline: &'a str,
    paragraphs: Vec<(&'a str, bool)>,
    images: Vec<ImageOut<'a>>,
    continues_to: Option<&'a str>,
    continued_from: Option<&'a str>,
    slug: &'a str,
    label: &'a str,
    digest: &'a str,
    face: Option<(&'a str, i64)>,
}

impl<'a> From<&'a Article> for ArticleOut<'a> {
    fn from(a: &'a Article) -> Self {
        ArticleOut {
            section: &a.section,
            headline: &a.headline,
            deck: &a.deck,
            byline: &a.byline,
            paragraphs: a
                .paragraphs
                .iter()
                .map(|p| (p.text.as_str(), p.sub))
                .collect(),
            images: a
                .images
                .iter()
                .map(|i| ImageOut {
                    rect: rect(&i.rect),
                    caption: &i.caption,
                    credit: &i.credit,
                    after_paragraph: i.after_paragraph,
                    page: i.page,
                })
                .collect(),
            continues_to: a.continues_to.as_deref(),
            continued_from: a.continued_from.as_deref(),
            slug: &a.slug,
            label: &a.label,
            digest: &a.digest,
            face: a.face.as_ref().map(|(fam, size)| (fam.as_str(), *size)),
        }
    }
}

#[derive(Serialize)]
struct PageResultOut<'a> {
    page: i64,
    folio: Option<&'a str>,
    section: Option<&'a str>,
    width: f64,
    height: f64,
    blocks: Vec<BlockOut<'a>>,
    articles: Vec<ArticleOut<'a>>,
    small: Vec<usize>,
}

#[derive(Serialize)]
struct PagesOut<'a> {
    format: u32,
    stage: &'static str,
    pages: Vec<PageResultOut<'a>>,
}

fn pages_document<'a>(pages: &[&'a PageResult]) -> PagesOut<'a> {
    PagesOut {
        format: FORMAT,
        stage: "pages",
        pages: pages
            .iter()
            .map(|p| PageResultOut {
                page: p.num,
                folio: p.folio.as_deref(),
                section: p.section.as_deref(),
                width: num(p.width),
                height: num(p.height),
                blocks: p.blocks.iter().map(BlockOut::from).collect(),
                articles: p.articles.iter().map(ArticleOut::from).collect(),
                small: p.small.iter().map(|r| r.order).collect(),
            })
            .collect(),
    }
}

/// Writes `<stage>.json` into `directory`, creating it.
fn write(directory: &Path, stage: &str, document: &impl Serialize) -> Result<()> {
    fs::create_dir_all(directory).map_err(|e| Error::io("create", directory, e))?;
    let path = directory.join(format!("{stage}.json"));
    let failed = |e| Error::io("write", &path, e);
    let mut out = BufWriter::new(fs::File::create(&path).map_err(failed)?);
    serde_json::to_writer(&mut out, document).map_err(|e| failed(e.into()))?;
    out.flush().map_err(failed)
}

/// Writes `extract.json` into `directory`, creating it.
pub fn write_extract(pages: &[Page], directory: &Path) -> Result<()> {
    write(directory, "extract", &extract_document(pages))
}

/// Writes `lines.json` into `directory`, creating it. `pages` are in page order.
pub fn write_lines(issue: &Learnt, pages: &[PageLines], directory: &Path) -> Result<()> {
    write(directory, "lines", &lines_document(issue, pages))
}

/// Writes `groups.json` into `directory`, creating it. `pages` are in page order.
pub fn write_groups(pages: &[PageGroups<'_>], directory: &Path) -> Result<()> {
    write(directory, "groups", &groups_document(pages))
}

/// Writes `pages.json` into `directory`, creating it: each page as [`crate::page::parse_page`] returned it, in
/// page order.
pub fn write_pages(pages: &[&PageResult], directory: &Path) -> Result<()> {
    write(directory, "pages", &pages_document(pages))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Drawn, Shape, Vertical};

    #[test]
    fn the_dump_has_the_documented_shape() {
        let page = Page {
            num: 2,
            width: 918.0,
            height: 1188.0,
            crop: [0.0, 0.0, 918.0, 1188.0],
            runs: vec![Run {
                x: 1.000_04,
                y: 2.0,
                w: 3.0,
                h: 4.0,
                fam: "Made".into(),
                size: 12,
                text: "made up".into(),
                order: 7,
                bold: true,
                glue: false,
            }],
            images: vec![[1.0, 2.0, 3.0, 4.0]],
            shapes: vec![Shape {
                rect: [0.0, 1.0, 2.0, 1.0],
                stroke: true,
            }],
            objects: [(
                7,
                Drawn {
                    text_object: 3,
                    form: 0,
                },
            )]
            .into(),
            vertical: vec![Vertical {
                rect: [1.0; 4],
                text: "side".into(),
            }],
        };
        let found = serde_json::to_value(extract_document(&[page])).unwrap();
        assert_eq!(
            found,
            serde_json::json!({"format": 1, "stage": "extract", "pages": [{
                "page": 2, "width": 918.0, "height": 1188.0, "crop": [0.0, 0.0, 918.0, 1188.0],
                "runs": [{"x": 1.0, "y": 2.0, "w": 3.0, "h": 4.0, "fam": "Made", "size": 12, "text": "made up",
                          "order": 7, "bold": true, "glue": false}],
                "images": [[1.0, 2.0, 3.0, 4.0]],
                "shapes": [[0.0, 1.0, 2.0, 1.0, "stroke"]],
                "vertical": [{"box": [1.0, 1.0, 1.0, 1.0], "text": "side"}],
                "objects": [[7, 3, 0]]}]})
        );
    }
}
