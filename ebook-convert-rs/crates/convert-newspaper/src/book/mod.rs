//! A parsed [`Issue`] as a [`BookDocument`]: contents of sections and headlines, photographs cut from the page in
//! their place, advertisements in a section of their own and working "continued" links.
//!
//! A port of `newspaper/newsparse/epub.py`. The documents, their names, the reading order and the contents are
//! what it writes; the package around them is the EPUB writer's.

mod render;
mod tables;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use indexmap::IndexMap;

use convert_core::book::{BookDocument, Epub3, ManifestData, ManifestItem, TocEntry};

use crate::extract::Rect;
use crate::geom;
use crate::issue::Issue;
use crate::page::{Block, BlockKind, PageResult};
use crate::stitch::IssueArticle;
use crate::{py, Error, Result};

use render::Picture;
use tables::Table;

const CSS: &str = concat!(
    "body{margin:0 4%}h1{font-size:1.4em}h2{font-size:1.3em;margin-bottom:.2em}\n",
    "h3{font-size:1.05em}.deck{font-style:italic}.byline,.nav,.jump{font-size:.8em}p{margin:0;text-indent:1.2em}\n",
    ".byline,.deck,.nav,.lead,.jump{text-indent:0;margin:.3em 0}img{max-width:100%}",
    "table{border-collapse:collapse;font-size:.75em}\n",
    ".figure{page-break-inside:avoid;break-inside:avoid;margin:.6em 0}.figure img{max-height:80vh}\n",
    ".caption{text-indent:0;font-size:.75em;margin:.2em 0}.credit{font-size:.8em;color:#777}",
    "th,td{border-bottom:1px solid #999;padding:2px 4px;text-align:left}li{margin:.4em 0}",
);
/// A fixed date, so that the same issue gives the same book.
const MODIFIED: &str = "2026-01-01T00:00:00Z";

/// What the caller chooses about a book.
#[derive(Debug, Clone)]
pub struct BookOptions {
    /// Whether advertisements get a section of their own, or are left out.
    pub ads: bool,
    /// The title; `None` or empty: the profile's name in capitals and the file's name.
    pub title: Option<String>,
    /// The authors, if any.
    pub authors: Vec<String>,
    /// The language tag.
    pub language: String,
}

impl Default for BookOptions {
    fn default() -> Self {
        BookOptions {
            ads: true,
            title: None,
            authors: Vec::new(),
            language: "en".to_owned(),
        }
    }
}

/// Text without the characters XML cannot hold.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|&c| {
            !matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
        })
        .collect()
}

/// Text as it stands in a document or an attribute.
fn esc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in clean(text).chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

fn said(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// Characters `..count` of `text`.
fn first(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(at, _)| &text[..at])
}

fn id(place: usize) -> String {
    format!("a{}", place + 1)
}

/// The first paragraph that is not a subheading.
fn lead(a: &IssueArticle) -> &str {
    a.article
        .paragraphs
        .iter()
        .find(|p| !p.sub)
        .map_or("", |p| p.text.as_str())
}

fn title_of(a: &IssueArticle) -> String {
    if !a.article.headline.is_empty() {
        a.article.headline.clone()
    } else if !lead(a).is_empty() {
        format!("{}…", first(lead(a), 60))
    } else {
        "Untitled".to_owned()
    }
}

/// The line that says where a story goes on to or comes from. `direction`: `on` or `from`.
fn jump_line(
    articles: &[IssueArticle],
    a: &IssueArticle,
    direction: &str,
    want: Option<&str>,
) -> String {
    let Some(want) = want else {
        return String::new();
    };
    let words = match want {
        "next" => format!("Continued {direction} the next page"),
        "prev" => format!("Continued {direction} the previous page"),
        _ => format!("Continued {direction} page {want}"),
    };
    match a.link.and_then(|i| articles.get(i).map(|to| (i, to))) {
        Some((i, to)) => format!(
            "<p class=\"jump\"><a href=\"{}.xhtml\">{}: {}</a></p>",
            id(i),
            esc(&words),
            esc(&title_of(to))
        ),
        None => format!(
            "<p class=\"jump\">{} (not found in this book)</p>",
            esc(&words)
        ),
    }
}

/// What one file of the book is made from.
enum Content {
    Css,
    Xhtml(String),
    Picture(Picture),
}

/// The files of the book by name, in the order first added.
#[derive(Default)]
struct Files(IndexMap<String, Content>);

impl Files {
    fn page(&mut self, path: &str, heading: &str, body: &str) -> Result<()> {
        let document = format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<html xmlns=\"http://www.w3.org/1999/xhtml\" \
             xmlns:epub=\"http://www.idpf.org/2007/ops\"><head><title>{}</title>\
             <link rel=\"stylesheet\" type=\"text/css\" href=\"style.css\"/></head><body>{body}</body></html>",
            esc(heading)
        );
        roxmltree::Document::parse(&document).map_err(|e| Error::Book {
            reason: format!("{path} is not well-formed at {}", e.pos()),
        })?;
        self.0.insert(path.to_owned(), Content::Xhtml(document));
        Ok(())
    }

    fn picture(&mut self, path: &str, page: i64, rect: Option<Rect>, width: usize, quality: u8) {
        let picture = Picture {
            page,
            rect,
            width,
            quality,
        };
        self.0.insert(path.to_owned(), Content::Picture(picture));
    }
}

/// A table or graphic of a page: rebuilt as rows, or only its box.
enum Boxed {
    Rows(Table),
    Picture(Rect),
}

impl Boxed {
    fn rect(&self) -> Rect {
        match self {
            Boxed::Rows(table) => table.rect,
            Boxed::Picture(rect) => *rect,
        }
    }
}

/// The page's table and graphic boxes, with rows where they could be rebuilt.
fn page_tables(pdf: &Path, page: &PageResult) -> Vec<Boxed> {
    let boxes: Vec<Rect> = page
        .blocks
        .iter()
        .filter(|b| b.kind == BlockKind::Table)
        .map(|b| b.rect)
        .collect();
    if boxes.is_empty() {
        return Vec::new();
    }
    let built = if page.small.is_empty() {
        Vec::new()
    } else {
        tables::find(pdf, page.num, &page.small).unwrap_or_else(|e| {
            log::warn!("tables of page {} are pictures: {e}", page.num);
            Vec::new()
        })
    };
    let mut out = Vec::new();
    for rect in boxes {
        let inside: Vec<&Table> = built
            .iter()
            .filter(|t| geom::overlap(t.rect, rect) > 0.8 * geom::area(t.rect))
            .collect();
        let covered: f64 = inside.iter().map(|t| geom::area(t.rect)).sum();
        // real rows only when they are the whole thing
        if !inside.is_empty() && covered > 0.6 * geom::area(rect) {
            out.extend(inside.into_iter().map(|t| Boxed::Rows(t.clone())));
        } else {
            out.push(Boxed::Picture(rect));
        }
    }
    out
}

fn table_html(files: &mut Files, page: i64, table: &Boxed, key: &str) -> String {
    match table {
        Boxed::Rows(t) => {
            let cells = |row: &[String], tag: &str| {
                row.iter()
                    .map(|c| format!("<{tag}>{}</{tag}>", esc(c)))
                    .collect::<String>()
            };
            let rows: String = t
                .rows
                .iter()
                .map(|r| format!("<tr>{}</tr>", cells(r, "td")))
                .collect();
            let caption = if t.title.is_empty() {
                String::new()
            } else {
                format!("<caption>{}</caption>", esc(&t.title))
            };
            format!(
                "<table>{caption}<thead><tr>{}</tr></thead><tbody>{rows}</tbody></table>",
                cells(&t.header, "th")
            )
        }
        Boxed::Picture(rect) => {
            files.picture(&format!("img/{key}.jpg"), page, Some(*rect), 1100, 70);
            format!("<p class=\"lead\"><img src=\"img/{key}.jpg\" alt=\"table or graphic\"/></p>")
        }
    }
}

fn article_body(
    files: &mut Files,
    articles: &[IssueArticle],
    place: usize,
    tables_here: &[String],
) -> String {
    let whole = &articles[place];
    let a = &whole.article;
    let mut body = format!("<h2>{}</h2>", esc(&title_of(whole)));
    for deck in &a.deck {
        let _ = write!(body, "<p class=\"deck\">{}</p>", esc(deck));
    }
    if !a.byline.is_empty() {
        let _ = write!(body, "<p class=\"byline\">{}</p>", esc(&a.byline));
    }
    if !whole.joined {
        body += &jump_line(articles, whole, "from", said(&a.continued_from));
    }
    // by the number of paragraphs before them
    let mut figures: IndexMap<usize, String> = IndexMap::new();
    for (n, image) in a.images.iter().enumerate() {
        let key = format!("img/{}-{n}.jpg", id(place));
        files.picture(&key, image.page, Some(image.rect), 1000, 65);
        let mut under = esc(&image.caption);
        if !image.credit.is_empty() {
            let _ = write!(
                under,
                " <span class=\"credit\">{}</span>",
                esc(&image.credit)
            );
        }
        let under = if py::strip(&under).is_empty() {
            String::new()
        } else {
            format!("<p class=\"caption\">{under}</p>")
        };
        let alt = if image.caption.is_empty() {
            "photo"
        } else {
            &image.caption
        };
        let _ = write!(
            figures.entry(image.after_paragraph).or_default(),
            "<div class=\"figure\"><img src=\"{key}\" alt=\"{}\"/>{under}</div>",
            esc(alt)
        );
    }
    body += &figures.shift_remove(&0).unwrap_or_default();
    for (n, paragraph) in a.paragraphs.iter().enumerate() {
        let tag = if paragraph.sub { "h3" } else { "p" };
        let _ = write!(body, "<{tag}>{}</{tag}>", esc(&paragraph.text));
        body += &figures.shift_remove(&(n + 1)).unwrap_or_default();
    }
    body.extend(figures.into_values());
    body.extend(tables_here.iter().map(String::as_str));
    if !whole.joined {
        body += &jump_line(articles, whole, "on", said(&a.continues_to));
    } else if let Some(tail) = said(&whole.tail_continues) {
        let _ = write!(
            body,
            "<p class=\"jump\">Continued on page {}</p>",
            esc(tail)
        );
    }
    body
}

/// What the parse of a page could not give to any story but a reader may miss.
#[derive(Debug, Default)]
struct Leftovers<'a> {
    /// Pictures, each with the small type under it.
    pictures: Vec<(&'a Block, String)>,
    /// Passages of prose.
    passages: Vec<&'a str>,
}

impl Leftovers<'_> {
    fn is_empty(&self) -> bool {
        self.pictures.is_empty() && self.passages.is_empty()
    }
}

fn leftovers(page: &PageResult) -> Leftovers<'_> {
    let free: Vec<&Block> = page.blocks.iter().filter(|b| b.article.is_none()).collect();
    let mut out = Leftovers::default();
    let mut used = vec![false; free.len()];
    for photo in free.iter().filter(|b| b.kind == BlockKind::Photo) {
        let mut under: Vec<&Block> = Vec::new();
        for (i, b) in free.iter().enumerate() {
            let below = b.rect[1] - photo.rect[3];
            if matches!(b.kind, BlockKind::Caption | BlockKind::Credit)
                && geom::x_overlap(b.rect, photo.rect) > 0.0
                && (-30.0..=60.0).contains(&below)
            {
                used[i] = true;
                under.push(b);
            }
        }
        under.sort_by(|a, b| {
            py::order(a.rect[1], b.rect[1]).then_with(|| py::order(a.rect[0], b.rect[0]))
        });
        let caption: Vec<&str> = under.iter().map(|b| b.text.as_str()).collect();
        out.pictures.push((photo, caption.join(" ")));
    }
    for (i, b) in free.iter().enumerate() {
        let length = py::length(&b.text);
        if matches!(b.kind, BlockKind::Other | BlockKind::Caption)
            && !used[i]
            && length >= 300
            && b.text
                .chars()
                .filter(|&c| py::is_alpha(c) || py::is_space(c))
                .count() as f64
                >= 0.85 * length as f64
        {
            out.passages.push(&b.text);
        }
    }
    out
}

/// An entry of a section's page and of the contents.
struct Entry {
    path: String,
    title: String,
    text: String,
}

/// The title of an issue's book when none is given.
fn default_title(issue: &Issue, pdf: &Path) -> String {
    let name = pdf.file_name().unwrap_or_default().to_string_lossy();
    let cut = name.len().checked_sub(4).filter(|&at| {
        name.get(at..)
            .is_some_and(|end| end.eq_ignore_ascii_case(".pdf"))
    });
    format!(
        "{} {}",
        issue.profile.to_uppercase(),
        &name[..cut.unwrap_or(name.len())]
    )
}

/// The documents of the book, the pictures still to be cut.
struct Laid {
    files: Files,
    /// The documents after the first page and the contents, in reading order.
    order: Vec<String>,
    /// The contents.
    toc: Vec<Heading>,
}

/// `(label, document, [(document, label)])`: a line of the contents and those under it.
type Heading = (String, String, Vec<(String, String)>);

/// Writes every document of the book. `pdf` is read for the second opinion on tables only.
fn lay_out(issue: &Issue, pdf: &Path, ads: bool) -> Result<Laid> {
    let Some(&front) = issue.pages.keys().next() else {
        return Err(Error::Book {
            reason: "no pages were read".into(),
        });
    };
    let mut files = Files::default();
    files.0.insert("style.css".into(), Content::Css);
    let articles = &issue.articles;

    let left: BTreeMap<i64, Leftovers> = issue
        .pages
        .iter()
        .map(|(&num, page)| (num, leftovers(page)))
        .collect();

    let mut attached: Vec<Vec<String>> = vec![Vec::new(); articles.len()];
    let mut loose = Vec::new();
    for (&num, page) in &issue.pages {
        for (i, table) in page_tables(pdf, page).iter().enumerate() {
            let piece = table_html(&mut files, num, table, &format!("t{num}-{i}"));
            let rect = table.rect();
            // the first story with a column beside it
            let home = page
                .blocks
                .iter()
                .filter(|b| {
                    b.kind == BlockKind::Body
                        && geom::x_overlap(b.rect, rect) > 0.0
                        && geom::distance(b.rect, rect) < 20.0
                })
                .filter_map(|b| b.article)
                .min();
            match home.and_then(|i| attached.get_mut(i)) {
                Some(pieces) => pieces.push(piece),
                None => loose.push(piece),
            }
        }
    }

    let mut sections: IndexMap<String, Vec<usize>> = IndexMap::new();
    for (i, a) in articles.iter().enumerate() {
        if a.article.headline.is_empty() {
            continue;
        }
        let name = if a.article.digest.is_empty() {
            py::title(&a.article.section)
        } else {
            a.article.digest.clone()
        };
        sections.entry(name).or_default().push(i);
    }
    // kept so nothing is lost, but out of the way of the real contents
    let unplaced: Vec<usize> = (0..articles.len())
        .filter(|&i| articles[i].article.headline.is_empty())
        .collect();
    if !unplaced.is_empty() {
        sections.insert("Unplaced pieces".into(), unplaced);
    }

    let mut pages_of: IndexMap<String, Vec<i64>> = IndexMap::new();
    for (&num, page) in &issue.pages {
        if !left[&num].is_empty() {
            let name = py::title(page.section.as_deref().unwrap_or(""));
            pages_of.entry(name).or_default().push(num);
        }
    }
    for name in pages_of.keys() {
        sections.entry(name.clone()).or_default();
    }

    let mut order = Vec::new();
    let mut toc = Vec::new();
    let flat: Vec<usize> = sections.values().flatten().copied().collect();
    let mut following: Vec<Option<usize>> = vec![None; articles.len()];
    for pair in flat.windows(2) {
        following[pair[0]] = Some(pair[1]);
    }
    for (s_i, (name, items)) in sections.iter().enumerate() {
        let section_path = format!("s{s_i}.xhtml");
        let mut entries = Vec::new();
        order.push(section_path.clone());
        for &i in items {
            let a = &articles[i];
            let path = format!("{}.xhtml", id(i));
            let mut body = article_body(&mut files, articles, i, &attached[i]);
            let next = following[i]
                .map(|n| format!("<a href=\"{}.xhtml\">Next</a> · ", id(n)))
                .unwrap_or_default();
            let _ = write!(
                body,
                "<p class=\"nav\">{next}<a href=\"{section_path}\">{} contents</a> · page {}</p>",
                esc(name),
                a.article.page
            );
            files.page(&path, &title_of(a), &body)?;
            order.push(path.clone());
            entries.push(Entry {
                path,
                title: title_of(a),
                text: format!("{}…", first(lead(a), 110)),
            });
        }
        if let Some(pages) = pages_of.get(name) {
            let path = format!("m{s_i}.xhtml");
            let mut body = format!("<h2>Also in {}</h2>", esc(name));
            for &num in pages {
                let _ = write!(body, "<h3>Page {num}</h3>");
                for (i, (photo, caption)) in left[&num].pictures.iter().enumerate() {
                    let key = format!("img/m{num}-{i}.jpg");
                    files.picture(&key, photo.page, Some(photo.rect), 800, 60);
                    let under = if caption.is_empty() {
                        String::new()
                    } else {
                        format!("<p class=\"caption\">{}</p>", esc(caption))
                    };
                    let alt = if caption.is_empty() {
                        "picture"
                    } else {
                        caption
                    };
                    let _ = write!(
                        body,
                        "<div class=\"figure\"><img src=\"{key}\" alt=\"{}\"/>{under}</div>",
                        esc(alt)
                    );
                }
                for passage in &left[&num].passages {
                    let _ = write!(body, "<p>{}</p>", esc(passage));
                }
            }
            let _ = write!(
                body,
                "<p class=\"nav\"><a href=\"{section_path}\">{} contents</a></p>",
                esc(name)
            );
            files.page(&path, &format!("Also in {name}"), &body)?;
            order.push(path.clone());
            entries.push(Entry {
                path,
                title: "Also on these pages".into(),
                text: "Pictures and text that belong to no story".into(),
            });
        }
        let list: String = entries
            .iter()
            .map(|e| {
                format!(
                    "<li><a href=\"{}\">{}</a><br/><small>{}</small></li>",
                    e.path,
                    esc(&e.title),
                    esc(&e.text)
                )
            })
            .collect();
        files.page(
            &section_path,
            name,
            &format!("<h1>{}</h1><ul>{list}</ul>", esc(name)),
        )?;
        let children = entries.into_iter().map(|e| (e.path, e.title)).collect();
        toc.push((name.clone(), section_path, children));
    }

    if !loose.is_empty() {
        files.page(
            "tables.xhtml",
            "Tables and graphics",
            &format!("<h1>Tables and graphics</h1>{}", loose.concat()),
        )?;
        order.push("tables.xhtml".into());
        toc.push((
            "Tables and graphics".into(),
            "tables.xhtml".into(),
            Vec::new(),
        ));
    }
    let adverts: Vec<&Block> = issue
        .pages
        .values()
        .flat_map(|p| &p.blocks)
        .filter(|b| ads && b.kind == BlockKind::Ad)
        .collect();
    if !adverts.is_empty() {
        let mut body = "<h1>Advertisements</h1>".to_owned();
        for (i, b) in adverts.iter().enumerate() {
            let key = format!("img/ad{i}.jpg");
            files.picture(&key, b.page, Some(b.rect), 1100, 60);
            let _ = write!(
                body,
                "<div class=\"figure\"><img src=\"{key}\" alt=\"advertisement, page {0}\"/>\
                 <p class=\"caption\">Page {0}</p></div>",
                b.page
            );
        }
        files.page("ads.xhtml", "Advertisements", &body)?;
        order.push("ads.xhtml".into());
        toc.push(("Advertisements".into(), "ads.xhtml".into(), Vec::new()));
    }

    files.picture("img/cover.jpg", front, None, 1000, 72);
    files.picture("img/front.jpg", front, None, 1600, 72);
    files.page(
        "front.xhtml",
        "First page, as printed",
        "<p class=\"lead\"><img src=\"img/front.jpg\" alt=\"The first page\"/></p>",
    )?;
    toc.insert(
        0,
        (
            "First page, as printed".into(),
            "front.xhtml".into(),
            Vec::new(),
        ),
    );

    let link = |path: &str, label: &str| format!("<a href=\"{path}\">{}</a>", esc(label));
    let list: String = toc
        .iter()
        .map(|(label, path, children)| {
            let inner: String = children
                .iter()
                .map(|(path, label)| format!("<li>{}</li>", link(path, label)))
                .collect();
            let inner = if children.is_empty() {
                inner
            } else {
                format!("<ol>{inner}</ol>")
            };
            format!("<li>{}{inner}</li>", link(path, label))
        })
        .collect();
    files.page(
        "nav.xhtml",
        "Contents",
        &format!("<nav epub:type=\"toc\"><h1>Contents</h1><ol>{list}</ol></nav>"),
    )?;
    Ok(Laid { files, order, toc })
}

/// Makes the book of an issue. `pdf`: the file the issue was parsed from, which pictures are cut from.
pub fn build(issue: &Issue, pdf: &Path, options: &BookOptions) -> Result<BookDocument> {
    let pdf = std::fs::canonicalize(pdf).map_err(|e| Error::io("read", pdf, e))?;
    let title = options
        .title
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| default_title(issue, &pdf));
    let Laid { files, order, toc } = lay_out(issue, &pdf, options.ads)?;

    let wanted: Vec<Picture> = files
        .0
        .values()
        .filter_map(|c| match c {
            Content::Picture(p) => Some(*p),
            _ => None,
        })
        .collect();
    let sizes = issue
        .pages
        .iter()
        .map(|(&num, p)| (num, (p.width, p.height)))
        .collect();
    let mut pictures = render::pictures(&pdf, &wanted, &sizes)?.into_iter();

    let mut book = BookDocument::new();
    book.version = "3.0".into();
    book.uid = Some(uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, title.as_bytes()).to_string());
    book.metadata.set("title", clean(&title));
    book.metadata.set("language", clean(&options.language));
    for author in &options.authors {
        book.metadata.add("creator", clean(author));
    }

    let mut ids: IndexMap<String, String> = IndexMap::new();
    for (n, (path, content)) in files.0.into_iter().enumerate() {
        let item_id = format!("i{n}");
        let (media_type, data) = match content {
            Content::Css => ("text/css", ManifestData::Css(CSS.into())),
            Content::Xhtml(document) => ("application/xhtml+xml", ManifestData::Xhtml(document)),
            // one was made for each, in this order
            Content::Picture(_) => (
                "image/jpeg",
                ManifestData::Binary(pictures.next().unwrap_or_default()),
            ),
        };
        book.manifest
            .add(ManifestItem::new(&item_id, &path, media_type, data));
        ids.insert(path, item_id);
    }
    for path in ["front.xhtml", "nav.xhtml"]
        .into_iter()
        .chain(order.iter().map(String::as_str))
    {
        book.spine.push(ids[path].clone(), true);
    }
    for (label, path, children) in toc {
        let mut entry = TocEntry::new(clean(&label), path);
        for (path, label) in children {
            entry.add_child(TocEntry::new(clean(&label), path));
        }
        book.toc.add(entry);
    }
    book.epub3 = Some(Epub3 {
        modified: MODIFIED.into(),
        nav_id: ids["nav.xhtml"].clone(),
        cover_id: ids["img/cover.jpg"].clone(),
    });
    Ok(book)
}

#[cfg(test)]
mod tests;
