//! A whole made-up page through `parse_page`.

use super::*;
use crate::extract::{Shape, Vertical};

fn run(x: f64, y: f64, text: &str, w: f64, size: i64, family: &str, order: usize) -> Run {
    Run {
        x,
        y,
        w,
        h: size as f64 + 2.0,
        fam: family.into(),
        size,
        text: text.into(),
        order,
        bold: false,
        glue: false,
    }
}

fn profile(more: &str) -> Profile {
    let text =
        format!("body = '^Text$'\nbody_sizes = [14, 14]\nhead = '^Head$'\nhead_min = 30\n{more}");
    Profile::parse(&text, "test").unwrap()
}

/// Two columns under a headline, with a byline, a picture with its caption, and a pointer.
fn made_page() -> Page {
    let mut runs = vec![
        run(40.0, 60.0, "A Made Up Headline", 370.0, 40, "Head", 0),
        run(40.0, 112.0, "By Pat Doe", 80.0, 14, "Text", 1),
    ];
    for c in 0..2u32 {
        let x = 40.0 + 190.0 * f64::from(c);
        runs.extend((0..20).map(|i| {
            let text = format!("plain words of column {c} line {i} go on");
            let order = (10 + 20 * c + i) as usize;
            run(
                x,
                140.0 + 16.0 * f64::from(i),
                &text,
                170.0,
                14,
                "Text",
                order,
            )
        }));
    }
    runs.push(run(
        230.0,
        462.0,
        "Continued on page A4",
        150.0,
        14,
        "Text",
        60,
    ));
    runs.push(run(420.0, 345.0, "The quay at noon.", 150.0, 14, "Cap", 61));
    Page {
        num: 2,
        width: 900.0,
        height: 1200.0,
        crop: [0.0, 0.0, 900.0, 1200.0],
        runs,
        images: vec![[420.0, 140.0, 700.0, 340.0]],
        shapes: Vec::<Shape>::new(),
        objects: Default::default(),
        vertical: Vec::<Vertical>::new(),
    }
}

fn read(page: &Page, profile: &Profile) -> PageResult {
    let (_, mut pages) = parse_pages(std::slice::from_ref(page), profile).unwrap();
    pages.remove(0).1.result
}

#[test]
fn a_made_up_page_is_read_into_blocks_and_an_article() {
    let prof = profile("caption_faces = [['^Cap$', 14, 14]]\n");
    let result = read(&made_page(), &prof);
    assert_eq!(result.articles.len(), 1);
    let a = &result.articles[0];
    assert_eq!(a.headline, "A Made Up Headline");
    assert_eq!(a.byline, "By Pat Doe");
    assert_eq!(a.continues_to.as_deref(), Some("A4"));
    assert_eq!(a.face, Some(("Text".to_owned(), 14)));
    let said = a.text();
    assert!(said.find("column 0 line 19").unwrap() < said.find("column 1 line 0").unwrap());
    assert_eq!(a.images.len(), 1);
    assert_eq!(a.images[0].caption, "The quay at noon.");
    let kinds: Vec<(&str, Option<usize>)> = result
        .blocks
        .iter()
        .map(|b| (b.kind.name(), b.article))
        .collect();
    assert_eq!(
        kinds,
        [
            ("jump_out", Some(0)),
            ("caption", Some(0)),
            ("headline", Some(0)),
            ("byline", Some(0)),
            ("body", Some(0)),
            ("body", Some(0)),
            ("photo", Some(0)),
        ]
    );
}

#[test]
fn a_teaser_is_shown_but_is_no_article() {
    let prof = profile("teaser = 'go on'\n");
    let mut page = made_page();
    page.runs.truncate(4);
    page.runs.remove(1);
    page.images.clear();
    let result = read(&page, &prof);
    assert!(result.articles.is_empty());
    assert!(result
        .blocks
        .iter()
        .all(|b| b.kind == BlockKind::Other && b.article.is_none()));
}

#[test]
fn a_classified_page_is_sold_space() {
    let prof = profile("");
    let mut runs = vec![run(40.0, 10.0, "B8 CLASSIFIED", 100.0, 12, "Head", 0)];
    runs.extend((0..20).map(|i| {
        let y = 200.0 + 14.0 * f64::from(i);
        run(
            40.0,
            y,
            "notice of a sale at the court",
            150.0,
            11,
            "Small",
            i as usize + 1,
        )
    }));
    let lines = crate::lines::build(&runs, &prof, 170.0, &[]);
    let named: Vec<usize> = (0..lines.len()).collect();
    assert_eq!(sold_page(&lines, &named, 2000.0, &prof).len(), 20);
    assert!(sold_page(&lines, &named[1..], 2000.0, &prof).is_empty());
}

#[test]
fn a_page_with_nothing_on_it_parses() {
    let mut page = made_page();
    page.runs.clear();
    page.images.clear();
    let result = read(&page, &profile(""));
    assert!(result.blocks.is_empty() && result.articles.is_empty());
    assert_eq!(result.folio, None);
}
