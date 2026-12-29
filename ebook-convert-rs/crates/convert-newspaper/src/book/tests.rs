//! The book of made-up pages.

use super::*;
use crate::extract::Run;
use crate::page::{Article, Image, Paragraph};

fn block(kind: BlockKind, rect: Rect, text: &str, article: Option<usize>) -> Block {
    Block {
        kind,
        rect,
        text: text.into(),
        article,
        page: 1,
    }
}

fn story(headline: &str, section: &str, words: &str) -> IssueArticle {
    IssueArticle {
        article: Article {
            page: 1,
            headline: headline.into(),
            section: section.into(),
            paragraphs: vec![Paragraph {
                text: words.into(),
                sub: false,
            }],
            ..Article::default()
        },
        ..IssueArticle::default()
    }
}

/// Two pages: three stories (one with no headline), a digest item, a loose picture, a table and an advertisement.
fn issue() -> Issue {
    let mut page = PageResult::empty(1);
    page.section = Some("FRONT PAGE".into());
    page.blocks = vec![
        block(BlockKind::Body, [0.0, 0.0, 170.0, 300.0], "Words.", Some(0)),
        block(BlockKind::Table, [0.0, 310.0, 170.0, 400.0], "", None),
        block(BlockKind::Ad, [400.0, 0.0, 600.0, 200.0], "", None),
        block(BlockKind::Photo, [200.0, 500.0, 400.0, 700.0], "", None),
        block(
            BlockKind::Caption,
            [200.0, 710.0, 400.0, 730.0],
            "A quay.",
            None,
        ),
    ];
    let mut second = PageResult::empty(2);
    second.section = Some("THE SEA & O'ER".into());
    let mut first = story("Harbour <plan>", "FRONT PAGE", "The harbour was dredged.");
    first.article.deck = vec!["A \"deck\"".into()];
    first.article.byline = "By A. Writer".into();
    first.article.continues_to = Some("A2".into());
    first.link = Some(1);
    first.article.images = vec![Image {
        rect: [0.0, 0.0, 100.0, 100.0],
        caption: "Boats\u{1}".into(),
        credit: "A. Snapper".into(),
        after_paragraph: 1,
        page: 1,
    }];
    let mut other = story("Orchard fair", "THE SEA & O'ER", "Apples were shown.");
    other.article.page = 2;
    other.article.continued_from = Some("next".into());
    let mut digest = story("Short item", "FRONT PAGE", "One line.");
    digest.article.digest = "In brief".into();
    let stray = story("", "FRONT PAGE", "Words with no headline.");
    Issue {
        profile: "made".into(),
        pages: [(1, page), (2, second)].into(),
        articles: vec![first, other, digest, stray],
    }
}

fn document<'a>(laid: &'a Laid, path: &str) -> &'a str {
    match laid.files.0.get(path) {
        Some(Content::Xhtml(document)) => document,
        _ => panic!("no document {path}"),
    }
}

#[test]
fn contents_reading_order_and_links() {
    let laid = lay_out(&issue(), Path::new("/no/such.pdf"), true).unwrap();
    assert_eq!(
        laid.order,
        [
            "s0.xhtml",
            "a1.xhtml",
            "m0.xhtml",
            "s1.xhtml",
            "a2.xhtml",
            "s2.xhtml",
            "a3.xhtml",
            "s3.xhtml",
            "a4.xhtml",
            "ads.xhtml"
        ]
    );
    let labels: Vec<(&str, usize)> = laid
        .toc
        .iter()
        .map(|(name, _, children)| (name.as_str(), children.len()))
        .collect();
    assert_eq!(
        labels,
        [
            ("First page, as printed", 0),
            ("Front Page", 2),
            ("The Sea & O'Er", 1),
            ("In brief", 1),
            ("Unplaced pieces", 1),
            ("Advertisements", 0)
        ]
    );
    let first = document(&laid, "a1.xhtml");
    let expected = [
        "<h2>Harbour &lt;plan&gt;</h2>",
        "<p class=\"deck\">A &quot;deck&quot;</p><p class=\"byline\">By A. Writer</p>",
        "<p>The harbour was dredged.</p><div class=\"figure\"><img src=\"img/a1-0.jpg\" alt=\"Boats\"/>\
         <p class=\"caption\">Boats <span class=\"credit\">A. Snapper</span></p></div>",
        // the table is beside its column; with no rows it is a picture
        "<img src=\"img/t1-0.jpg\" alt=\"table or graphic\"/>",
        "<p class=\"jump\"><a href=\"a2.xhtml\">Continued on page A2: Orchard fair</a></p>",
        "<p class=\"nav\"><a href=\"a2.xhtml\">Next</a>",
        "<a href=\"s0.xhtml\">Front Page contents</a> · page 1</p>",
    ];
    for part in expected {
        assert!(first.contains(part), "{part} is not in {first}");
    }
    assert!(document(&laid, "a2.xhtml")
        .contains("Continued from the next page (not found in this book)"));
    assert!(document(&laid, "m0.xhtml").contains("alt=\"A quay.\""));
    assert!(document(&laid, "s0.xhtml").contains("<small>The harbour was dredged.…</small>"));
    let nav = document(&laid, "nav.xhtml");
    assert!(nav.contains(
        "<li><a href=\"s0.xhtml\">Front Page</a><ol><li><a href=\"a1.xhtml\">Harbour &lt;plan&gt;</a></li>"
    ));
    assert!(document(&laid, "a4.xhtml").contains("<h2>Words with no headline.…</h2>"));
}

#[test]
fn advertisements_can_be_left_out() {
    let laid = lay_out(&issue(), Path::new("/no/such.pdf"), false).unwrap();
    assert!(!laid.files.0.contains_key("ads.xhtml"));
    assert!(!laid.files.0.contains_key("img/ad0.jpg"));
    assert!(laid.toc.iter().all(|(name, ..)| name != "Advertisements"));
}

#[test]
fn a_book_of_no_pages_is_refused() {
    let empty = Issue {
        profile: "made".into(),
        pages: BTreeMap::new(),
        articles: Vec::new(),
    };
    assert!(lay_out(&empty, Path::new("/no/such.pdf"), true).is_err());
}

#[test]
fn a_table_of_rows_is_written_as_one() {
    let table = Boxed::Rows(Table {
        rect: [0.0; 4],
        header: vec!["Item".into(), "Price".into()],
        rows: vec![vec!["apples & pears".into(), "2".into()]],
        title: "Made up".into(),
    });
    assert_eq!(
        table_html(&mut Files::default(), 1, &table, "t1-0"),
        "<table><caption>Made up</caption><thead><tr><th>Item</th><th>Price</th></tr></thead>\
         <tbody><tr><td>apples &amp; pears</td><td>2</td></tr></tbody></table>"
    );
    // a page with no boxes asks for nothing
    let mut page = PageResult::empty(1);
    page.small = vec![Run {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
        fam: String::new(),
        size: 9,
        text: "1".into(),
        order: 0,
        bold: false,
        glue: false,
    }];
    assert!(page_tables(Path::new("/no/such.pdf"), &page).is_empty());
}

#[test]
fn leftovers_keep_pictures_and_prose() {
    let mut page = PageResult::empty(1);
    let passage = "words that nobody claimed ".repeat(20);
    page.blocks = vec![
        block(BlockKind::Photo, [100.0, 100.0, 400.0, 300.0], "", None),
        block(
            BlockKind::Caption,
            [100.0, 310.0, 400.0, 330.0],
            "A caption.",
            None,
        ),
        block(
            BlockKind::Other,
            [100.0, 400.0, 400.0, 900.0],
            &passage,
            None,
        ),
        block(
            BlockKind::Other,
            [500.0, 400.0, 800.0, 900.0],
            &"12 34 56 78 90 ".repeat(30),
            None,
        ),
    ];
    let found = leftovers(&page);
    assert_eq!(found.pictures.len(), 1);
    assert_eq!(found.pictures[0].1, "A caption.");
    assert_eq!(found.passages, [passage.as_str()]);
}

#[test]
fn the_default_title_is_the_profile_and_the_file() {
    let title = default_title(&issue(), Path::new("/in/some issue.PDF"));
    assert_eq!(title, "MADE some issue");
    assert_eq!(default_title(&issue(), Path::new("é")), "MADE é");
}
