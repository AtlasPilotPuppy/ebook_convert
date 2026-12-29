//! What on a page is not story text: advertisements ([`advertisements`]), photographs, captions and credits
//! ([`captions`]), tables and graphics ([`tables`]). Also what line building needs before those: the type families
//! of the paper and the pictures put together from their pieces.
//!
//! As in the rest of the crate, the lines of a page are one slice, `lines`, and the lines a search looks at are
//! named by their places in it.

mod ads;
mod captions;
mod tables;

use std::collections::BTreeSet;
use std::sync::LazyLock;

use crate::extract::{Page, Rect};
use crate::geom;
use crate::lines::{body_match, Line};
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

pub use ads::{advertisements, classified, classified_ads, columns_in, Sheet};
pub use captions::{captions, is_credit_text, side_line, Captions};
pub use tables::tables;

static STEM: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"^(?:[A-Z]+(?=[A-Z][a-z]|[-_0-9 ,]|$)|[A-Z]?[a-z]+)")
        .expect("a constant pattern compiles")
});

/// The type family a face belongs to: `FranklinITCStd-Light` is of `Franklin`, `NYTCheltenham` of `NYT`.
pub fn stem(family: &str) -> &str {
    STEM.captures(family)
        .and_then(|found| found.get(0))
        .map_or(family, |m| m.as_str())
}

/// The type families the paper itself sets stories in, learnt from the faces the profile names.
pub fn house_families(pages: &[Page], profile: &Profile) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for r in pages.iter().flat_map(|page| &page.runs) {
        let size = r.size as f64;
        if body_match(r, profile)
            || (profile.head.is_match(&r.fam) && size >= profile.head_min)
            || profile.is_caption_face(&r.fam, r.size)
            || profile.is_byline_face(&r.fam, r.size)
            || profile.is_credit_face(&r.fam, r.size)
        {
            out.insert(stem(&r.fam).to_owned());
        }
    }
    out
}

/// A picture is often drawn in strips or tiles: the pieces that touch, joined and kept to the visible page.
pub fn merged_images(page: &Page) -> Vec<Rect> {
    let boxes: Vec<Rect> = page
        .images
        .iter()
        .copied()
        .filter(|&b| geom::area(b) > 60.0)
        .collect();
    geom::clusters(&boxes, 1.5)
        .into_iter()
        .filter_map(|members| geom::union(members.into_iter().map(|i| boxes[i])))
        .map(|b| geom::intersection(b, page.crop))
        .filter(|&b| geom::area(b) > 100.0)
        .collect()
}

/// How many characters the lines named hold.
fn chars(lines: &[Line], named: &[usize]) -> usize {
    named.iter().map(|&i| py::length(&lines[i].text)).sum()
}

/// Whether the line's first run is story text.
fn is_story(line: &Line, profile: &Profile) -> bool {
    line.runs.first().is_some_and(|r| body_match(r, profile))
}

/// The pictures that are photographs, top to bottom: not specks, strips, the masthead, a part of an advertisement
/// or a tint behind a story.
pub fn photographs(
    page: &Page,
    lines: &[Line],
    named: &[usize],
    images: &[Rect],
    ads: &[Rect],
    profile: &Profile,
) -> Vec<Rect> {
    let total = page.width * page.height;
    let mut out: Vec<Rect> = images
        .iter()
        .copied()
        .filter(|&b| {
            let (w, h) = (b[2] - b[0], b[3] - b[1]);
            if w < 55.0 || h < 55.0 || w > 8.0 * h || h > 8.0 * w || geom::area(b) > 0.8 * total {
                return false;
            }
            if ads
                .iter()
                .any(|&a| geom::overlap(b, a) > 0.6 * geom::area(b))
            {
                return false;
            }
            if page.num == 1 && b[3] < 0.17 * page.height && w > 3.0 * h {
                return false; // the masthead
            }
            let behind = named.iter().filter(|&&i| {
                is_story(&lines[i], profile) && geom::centre_in(lines[i].rect(), b, 0.0)
            });
            behind.count() < 5 // else a tint behind a story
        })
        .collect();
    out.sort_by(|a, b| py::order(a[1], b[1]).then_with(|| py::order(a[0], b[0])));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_credit_face_belongs_to_the_house() {
        let profile = Profile::parse(
            "body = '^Text$'\nbody_sizes = [14, 14]\nhead = '^Head$'\nhead_min = 20\n\
             caption_credit = ['^Other-Credit$', 10, 11]\n",
            "test",
        )
        .unwrap();
        let mut credit = crate::lines::tests::run(0.0, 0.0, "PAT DOE", 80.0);
        (credit.fam, credit.size) = ("Other-Credit".into(), 10);
        let page = Page {
            num: 1,
            width: 1200.0,
            height: 2300.0,
            crop: [0.0, 0.0, 1200.0, 2300.0],
            runs: vec![credit],
            images: Vec::new(),
            shapes: Vec::new(),
            objects: Default::default(),
            vertical: Vec::new(),
        };
        assert!(house_families(&[page], &profile).contains(stem("Other-Credit")));
    }

    #[test]
    fn a_face_belongs_to_a_type_family() {
        assert_eq!(stem("FranklinITCStd-Light"), "Franklin");
        assert_eq!(stem("NYTCheltenham"), "NYT");
        assert_eq!(stem("LAText"), "LA");
        assert_eq!(stem("Sueca"), "Sueca");
        assert_eq!(stem("DJ5Exchange"), "DJ");
        assert_eq!(stem("9pt"), "9pt");
    }

    #[test]
    fn pieces_of_a_picture_are_joined_and_cropped() {
        let page = Page {
            num: 1,
            width: 500.0,
            height: 500.0,
            crop: [0.0, 0.0, 100.0, 500.0],
            runs: Vec::new(),
            images: vec![
                [10.0, 10.0, 60.0, 30.0],
                [10.0, 31.0, 160.0, 60.0],
                [200.0, 10.0, 205.0, 15.0],
                [300.0, 300.0, 400.0, 400.0],
            ],
            shapes: Vec::new(),
            objects: Default::default(),
            vertical: Vec::new(),
        };
        assert_eq!(merged_images(&page), [[10.0, 10.0, 100.0, 60.0]]);
    }
}
