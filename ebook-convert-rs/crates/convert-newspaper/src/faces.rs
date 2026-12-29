//! Faces the profile does not name, learnt from the issue: further story and headline faces, and the faces that
//! name a section.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};

use crate::extract::{Page, Rect, Run};
use crate::geom;
use crate::lines::body_match;
use crate::media::stem;
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::{py, Result};

/// Families that are a logo, a page number or ornaments.
static ORNAMENT: LazyLock<Pattern> = LazyLock::new(|| {
    Pattern::new(r"(?i)logo|pi\d*$|dingbat").expect("a constant pattern compiles")
});

/// `^(?:a|b)$` added to a pattern: the pattern, or one of these families.
fn or_families(pattern: &Pattern, families: &[String]) -> Result<Pattern> {
    let named: Vec<String> = families.iter().map(|f| py::escape(f)).collect();
    Pattern::new(&format!(
        "(?:{})|^(?:{})$",
        pattern.source(),
        named.join("|")
    ))
}

/// The profile, with further families counted as headlines.
pub fn with_head_faces(profile: &Profile, families: &[String]) -> Result<Profile> {
    let mut wider = profile.clone();
    if !families.is_empty() {
        wider.head = or_families(&profile.head, families)?;
    }
    Ok(wider)
}

/// The profile, with the families [`second_faces`] or [`page_faces`] found counted as story text, also at the
/// sizes they were found at.
pub fn with_second_faces(
    profile: &Profile,
    faces: &BTreeMap<String, BTreeSet<i64>>,
) -> Result<Profile> {
    let mut wider = profile.clone();
    if faces.is_empty() {
        return Ok(wider);
    }
    let families: Vec<String> = faces.keys().cloned().collect();
    wider.body = or_families(&profile.body, &families)?;
    wider.second_faces.extend(families);
    let (low, high) = profile.body_sizes;
    for (family, sizes) in faces {
        for &size in sizes {
            if !(low <= size as f64 && size as f64 <= high) {
                wider
                    .second_sizes
                    .entry(family.clone())
                    .or_default()
                    .insert(size);
            }
        }
    }
    Ok(wider)
}

/// Runs of one face stacked under one another: each joins the first stack whose last line starts where it does
/// and is at most `reach` of its own heights above.
fn stacks(mut runs: Vec<&Run>, reach: f64) -> Vec<Vec<&Run>> {
    runs.sort_by(|a, b| py::order(a.y, b.y).then_with(|| py::order(a.x, b.x)));
    let mut stacks: Vec<Vec<&Run>> = Vec::new();
    for r in runs {
        let at = stacks.iter_mut().find(|s| {
            s.last().is_some_and(|last| {
                (last.x - r.x).abs() <= 4.0 && 0.0 < r.y - last.y && r.y - last.y <= reach * r.h
            })
        });
        match at {
            Some(stack) => stack.push(r),
            None => stacks.push(vec![r]),
        }
    }
    stacks
}

/// `(digits, characters)` of the runs' text.
fn digits(runs: &[&Run]) -> (usize, usize) {
    runs.iter()
        .flat_map(|r| r.text.chars())
        .fold((0, 0), |(d, n), c| {
            (d + usize::from(py::is_digit(c)), n + 1)
        })
}

/// Families, beyond the profile's, that the paper also sets stories in: features often have a face of their own.
/// The sign is layout, a long column of prose in the paper's own type at text size: justified lines all one width,
/// or ragged ones (half as many again) mostly near the full width. Returns each family with the sizes it does so
/// at; a size a little outside the profile's counts too, as a features or sports face is often cut smaller.
pub fn second_faces(
    pages: &[Page],
    profile: &Profile,
    house: &BTreeSet<String>,
    colw: f64,
) -> BTreeMap<String, BTreeSet<i64>> {
    /// Lines of one width that make a column of prose.
    const NEED: usize = 8;
    let (low, high) = (profile.body_sizes.0 - 1.5, profile.body_sizes.1 + 1.5);
    let mut best: IndexMap<(&str, i64), usize> = IndexMap::new();
    for page in pages {
        let mut text: IndexMap<(&str, i64), Vec<&Run>> = IndexMap::new();
        for r in &page.runs {
            let size = r.size as f64;
            if low <= size
                && size <= high
                && 0.75 * colw <= r.w
                && r.w <= 1.5 * colw
                && house.contains(stem(&r.fam))
                && !profile.body.is_match(&r.fam)
                && !profile.drop.is_match(&r.fam)
                && !profile.is_caption_face(&r.fam, r.size)
                && !profile.is_credit_face(&r.fam, r.size)
                && !profile.is_byline_face(&r.fam, r.size)
            {
                text.entry((&r.fam, r.size)).or_default().push(r);
            }
        }
        for (face, runs) in text {
            // indented lines sit off the column's edge and short ones are not here: allow a few missing
            for stacked in stacks(runs, 4.5) {
                let (numbers, characters) = digits(&stacked);
                if numbers as f64 > 0.08 * characters as f64 {
                    continue; // results and listings
                }
                let widths: Vec<f64> = stacked.iter().map(|r| r.w).collect();
                let justified = widths
                    .iter()
                    .map(|w| widths.iter().filter(|&v| (v - w).abs() <= 3.0).count())
                    .max()
                    .unwrap_or(0);
                let widest = widths.iter().copied().reduce(py::max).unwrap_or_default();
                let ragged = widths.iter().filter(|&&v| v >= 0.8 * widest).count() * 2 / 3;
                let most = best.entry(face).or_default();
                *most = (*most).max(justified).max(ragged);
            }
        }
    }
    let mut out: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for ((family, size), lines) in best {
        if lines >= NEED {
            out.entry(family.to_owned()).or_default().insert(size);
        }
    }
    out
}

/// Faces that set a story on this page although the issue as a whole does not use them so: a long column of prose,
/// in the face kept for captions with no picture beside it, or in a feature face of another house under a large
/// headline. Layout outranks the list of faces.
pub fn page_faces(
    page: &Page,
    profile: &Profile,
    colw: f64,
    images: &[Rect],
) -> BTreeMap<String, BTreeSet<i64>> {
    /// Lines that make a long column.
    const NEED: usize = 10;
    let (low, high) = profile.body_sizes;
    let mut text: IndexMap<(&str, i64), Vec<&Run>> = IndexMap::new();
    for r in &page.runs {
        let size = r.size as f64;
        if 0.75 * colw <= r.w
            && r.w <= 1.5 * colw
            && !body_match(r, profile)
            && !profile.body.is_match(&r.fam)
            && !profile.drop.is_match(&r.fam)
            && !profile.head.is_match(&r.fam)
            && !profile.is_credit_face(&r.fam, r.size)
            && !profile.is_byline_face(&r.fam, r.size)
            && !profile.is_deck_face(&r.fam, r.size)
            && (profile.is_caption_face(&r.fam, r.size)
                || (low - 1.5 <= size && size <= high + 1.5))
        {
            text.entry((&r.fam, r.size)).or_default().push(r);
        }
    }
    let titles: Vec<&Run> = page
        .runs
        .iter()
        .filter(|r| r.size as f64 >= 2.0 * profile.head_min && !profile.drop.is_match(&r.fam))
        .collect();
    let mut found: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
    for ((family, size), runs) in text {
        for stacked in stacks(runs, 2.6) {
            let (numbers, characters) = digits(&stacked);
            if stacked.len() < NEED || numbers as f64 > 0.1 * characters as f64 {
                continue;
            }
            let widest = stacked
                .iter()
                .map(|r| r.w)
                .reduce(py::max)
                .unwrap_or_default();
            if 2 * stacked.iter().filter(|r| r.w >= 0.85 * widest).count() < stacked.len() {
                continue; // a list, not prose
            }
            let (first, last) = (stacked[0], stacked[stacked.len() - 1]);
            let bounds = [
                stacked
                    .iter()
                    .map(|r| r.x)
                    .reduce(py::min)
                    .unwrap_or(first.x),
                first.y,
                stacked
                    .iter()
                    .map(|r| r.x + r.w)
                    .reduce(py::max)
                    .unwrap_or(first.x),
                last.y + last.h,
            ];
            if profile.is_caption_face(family, size) {
                if images.iter().any(|&i| geom::distance(bounds, i) <= 40.0) {
                    continue;
                }
            } else if !titles.iter().any(|t| {
                let under = bounds[1] - (t.y + t.h);
                (-10.0..=300.0).contains(&under)
                    && geom::x_overlap([t.x, t.y, t.x + t.w, t.y + t.h], bounds) > 0.0
            }) {
                continue;
            }
            found.entry(family.to_owned()).or_default().insert(size);
        }
    }
    found
}

/// Cuts of a headline face that the profile missed, a condensed or display companion: they are named after it and
/// set much larger than the smallest headline.
pub fn sibling_heads(pages: &[Page], profile: &Profile) -> Vec<String> {
    let runs = || pages.iter().flat_map(|p| &p.runs);
    let stems: IndexSet<&str> = runs()
        .filter(|r| profile.head.is_match(&r.fam))
        .map(|r| r.fam.split('-').next().unwrap_or_default())
        .collect();
    let other = [
        &profile.body,
        &profile.head,
        &profile.drop,
        &profile.pullquote,
    ];
    let found: BTreeSet<&str> = runs()
        .filter(|r| {
            r.size as f64 >= 2.0 * profile.head_min
                && py::length(&r.text) > 1
                && stems.iter().any(|&s| r.fam != s && r.fam.starts_with(s))
                && !other.iter().any(|p| p.is_match(&r.fam))
        })
        .map(|r| r.fam.as_str())
        .collect();
    found.into_iter().map(str::to_owned).collect()
}

/// At least four letters and no digit.
fn a_name(text: &str) -> bool {
    text.chars().filter(|&c| py::is_alpha(c)).count() >= 4 && !text.chars().any(py::is_digit)
}

/// Is this a section's name set large in the middle of the head of a page, in a face of its own?
pub fn is_banner(run: &Run, page: &Page, profile: &Profile) -> bool {
    let across = (run.x, run.w);
    is_banner_at(&run.text, &run.fam, run.size, across, run.y, page, profile)
}

/// [`is_banner`] for a piece of text however it is held: `across` is `(left edge, width)`.
pub(crate) fn is_banner_at(
    text: &str,
    family: &str,
    size: i64,
    across: (f64, f64),
    y: f64,
    page: &Page,
    profile: &Profile,
) -> bool {
    let words = py::split(text).count();
    page.num > 1
        && y < 0.14 * page.height
        && size as f64 >= 1.4 * profile.head_min
        && (across.0 + across.1 / 2.0 - page.width / 2.0).abs() < 0.06 * page.width
        && 0 < words
        && words <= 4
        && a_name(text)
        && !family.to_lowercase().contains("logo")
        && !profile.head.is_match(family)
        && !profile.body.is_match(family)
}

/// Families trusted to name a section: the paper's own, and any that does so on two pages or more.
pub fn banner_faces(
    pages: &[Page],
    profile: &Profile,
    house: &BTreeSet<String>,
) -> BTreeSet<String> {
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for page in pages {
        let on: BTreeSet<&str> = page
            .runs
            .iter()
            .filter(|r| is_banner(r, page, profile))
            .map(|r| r.fam.as_str())
            .collect();
        for family in on {
            *seen.entry(family).or_default() += 1;
        }
    }
    seen.into_iter()
        .filter(|&(family, n)| n >= 2 || house.contains(stem(family)))
        .map(|(family, _)| family.to_owned())
        .collect()
}

/// Large words at the very head of a page, not in a face that sets stories.
pub fn names_a_section(run: &Run, page: &Page, profile: &Profile) -> bool {
    page.num > 1
        && run.y < 0.09 * page.height
        && run.size as f64 >= 1.4 * profile.head_min
        && a_name(&run.text)
        && py::split(&run.text).count() <= 4
        && !ORNAMENT.is_match(&run.fam)
        && !profile.head.is_match(&run.fam)
        && !profile.body.is_match(&run.fam)
}

/// Families the paper keeps for the names of its sections: large type found at the head of three or more pages,
/// on few pages only lower down. The name can then be read wherever on the head it sits.
pub fn running_faces(pages: &[Page], profile: &Profile) -> BTreeSet<String> {
    let mut top: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    let mut lower: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    for p in pages {
        for r in &p.runs {
            if r.size as f64 >= 1.4 * profile.head_min {
                if names_a_section(r, p, profile) {
                    top.entry(&r.fam).or_default().insert(p.num);
                } else if r.y >= 0.09 * p.height {
                    lower.entry(&r.fam).or_default().insert(p.num);
                }
            }
        }
    }
    top.into_iter()
        .filter(|(family, on)| {
            let elsewhere = lower.get(family).map_or(0, |l| l.difference(on).count());
            on.len() >= 3 && on.len() >= 2 * elsewhere
        })
        .map(|(family, _)| family.to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Page;

    fn profile(more: &str) -> Profile {
        let text = format!(
            "body = '^House-Text$'\nbody_sizes = [14, 14]\nhead = '^House-Head$'\nhead_min = 20\n{more}"
        );
        Profile::parse(&text, "test").unwrap()
    }

    fn run(x: f64, y: f64, text: &str, w: f64, size: i64, family: &str) -> Run {
        Run {
            x,
            y,
            w,
            h: size as f64 + 2.0,
            fam: family.into(),
            size,
            text: text.into(),
            order: 0,
            bold: false,
            glue: false,
        }
    }

    fn prose(rows: u32, size: i64, family: &str) -> Vec<Run> {
        (0..rows)
            .map(|i| {
                let y = 300.0 + 16.0 * f64::from(i);
                run(
                    40.0,
                    y,
                    "plain words of a made up line run on",
                    170.0,
                    size,
                    family,
                )
            })
            .collect()
    }

    fn page(num: i64, runs: Vec<Run>) -> Page {
        Page {
            num,
            width: 1200.0,
            height: 2000.0,
            crop: [0.0, 0.0, 1200.0, 2000.0],
            runs,
            images: Vec::new(),
            shapes: Vec::new(),
            objects: Default::default(),
            vertical: Vec::new(),
        }
    }

    fn house() -> BTreeSet<String> {
        ["House".to_owned()].into()
    }

    #[test]
    fn a_second_text_face_is_learnt_from_its_columns() {
        let prof = profile("");
        let found = second_faces(
            &[page(1, prose(12, 13, "House-Feature"))],
            &prof,
            &house(),
            170.0,
        );
        assert_eq!(found, [("House-Feature".to_owned(), [13].into())].into());
        let wider = with_second_faces(&prof, &found).unwrap();
        assert!(wider.body.is_match("House-Feature") && wider.body.is_match("House-Text"));
        assert!(!wider.body.is_match("House-Features") && !wider.body.is_match("HouseXFeature"));
        assert_eq!(wider.second_faces, ["House-Feature"]);
        assert!(crate::lines::body_size("House-Feature", 13, &wider));
        assert!(!crate::lines::body_size("House-Text", 13, &wider));
        let few = second_faces(
            &[page(1, prose(4, 14, "House-Feature"))],
            &prof,
            &house(),
            170.0,
        );
        assert!(few.is_empty());
    }

    #[test]
    fn a_long_column_in_the_caption_face_with_no_picture_is_story_text() {
        let prof = profile("caption_faces = [['^Small$', 12, 12]]\n");
        let sheet = page(2, prose(14, 12, "Small"));
        let found = page_faces(&sheet, &prof, 170.0, &[]);
        assert_eq!(found, [("Small".to_owned(), [12].into())].into());
        assert!(page_faces(&sheet, &prof, 170.0, &[[40.0, 100.0, 210.0, 280.0]]).is_empty());
    }

    #[test]
    fn a_companion_cut_of_the_headline_face_is_a_headline_face() {
        let prof = Profile::parse("head = '^Head-Roman$'\nhead_min = 20\n", "test").unwrap();
        let sheet = page(
            1,
            vec![
                run(0.0, 0.0, "Plain", 170.0, 24, "Head-Roman"),
                run(0.0, 80.0, "Very large", 170.0, 60, "HeadCondensed"),
                run(0.0, 200.0, "Elsewhere", 170.0, 60, "Stranger"),
            ],
        );
        let found = sibling_heads(&[sheet], &prof);
        assert_eq!(found, ["HeadCondensed"]);
        let wider = with_head_faces(&prof, &found).unwrap();
        assert!(wider.head.is_match("HeadCondensed") && wider.head.is_match("Head-Roman"));
    }

    #[test]
    fn a_section_banner_is_centred_at_the_head_of_an_inside_page() {
        let prof = profile("");
        let banner = run(540.0, 80.0, "GARDENS", 120.0, 36, "Banner");
        assert!(is_banner(&banner, &page(2, Vec::new()), &prof));
        assert!(!is_banner(&banner, &page(1, Vec::new()), &prof));
        let aside = run(40.0, 80.0, "GARDENS", 120.0, 36, "Banner");
        assert!(!is_banner(&aside, &page(2, Vec::new()), &prof));
        let pages = [page(2, vec![banner.clone()]), page(3, vec![banner])];
        let found = banner_faces(&pages, &prof, &house());
        assert_eq!(found, ["Banner".to_owned()].into());
        assert!(banner_faces(&pages[..1], &prof, &house()).is_empty());
    }

    #[test]
    fn a_face_kept_for_section_names_is_found_wherever_it_sits() {
        let pages: Vec<Page> = (2..5)
            .map(|n| page(n, vec![run(80.0, 60.0, "Gardens", 200.0, 36, "Name")]))
            .collect();
        let prof = profile("");
        assert_eq!(running_faces(&pages, &prof), ["Name".to_owned()].into());
        assert!(running_faces(&pages[..2], &prof).is_empty());
    }
}
