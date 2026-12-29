//! The first two steps of the parse: what is learnt from all the pages before any one is parsed, and a page's
//! printed lines.

use std::collections::{BTreeMap, BTreeSet};

use crate::extract::{Page, Rect};
use crate::faces;
use crate::group;
use crate::lines::{build, column_width, Line};
use crate::media;
use crate::profile::Profile;
use crate::{py, Result};

/// The column width taken when no page has enough text to measure one.
const USUAL_COLUMN: f64 = 190.0;

/// What is learnt from all the pages parsed.
#[derive(Debug, Clone)]
pub struct Learnt {
    /// The median of the pages' column widths.
    pub colw: f64,
    /// The stems of the paper's own type families.
    pub house: BTreeSet<String>,
    /// Further story faces, each with the sizes it sets stories at.
    pub second_faces: BTreeMap<String, BTreeSet<i64>>,
    /// Families added as headline faces.
    pub head_faces: Vec<String>,
    /// Families kept for the names of sections.
    pub running_heads: BTreeSet<String>,
    /// Families trusted to name a section in a banner.
    pub banners: BTreeSet<String>,
    /// The profile, widened by the faces above.
    pub profile: Profile,
}

/// Learns from the pages of an issue. `profile` is the publication's.
pub fn learn(pages: &[Page], profile: &Profile) -> Result<Learnt> {
    let house = media::house_families(pages, profile);
    let widths = pages.iter().filter_map(|p| column_width(&p.runs, profile));
    let colw = py::median(widths).unwrap_or(USUAL_COLUMN);
    let second_faces = faces::second_faces(pages, profile, &house, colw);
    let profile = faces::with_second_faces(profile, &second_faces)?;
    let running_heads = faces::running_faces(pages, &profile);
    let mut head_faces = faces::sibling_heads(pages, &profile);
    head_faces.retain(|family| !running_heads.contains(family));
    let profile = faces::with_head_faces(&profile, &head_faces)?;
    let banners = faces::banner_faces(pages, &profile, &house);
    Ok(Learnt {
        colw,
        house,
        second_faces,
        head_faces,
        running_heads,
        banners,
        profile,
    })
}

/// A page's printed lines, with what they were built from.
#[derive(Debug, Clone)]
pub struct PageLines {
    /// Page number, from 1.
    pub num: i64,
    /// This page's column width.
    pub colw: f64,
    /// Faces that set stories on this page only.
    pub page_faces: BTreeMap<String, BTreeSet<i64>>,
    /// The issue's profile, widened by those faces.
    pub profile: Profile,
    /// The stems of the paper's own families, with those of the faces above.
    pub house: BTreeSet<String>,
    /// Pictures, their pieces joined.
    pub images: Vec<Rect>,
    /// Level ruled lines, before advertisements and pictures are known.
    pub hrules: Vec<Rect>,
    /// Upright ruled lines, likewise.
    pub vrules: Vec<Rect>,
    /// The lines, top to bottom.
    pub lines: Vec<Line>,
}

/// Builds the lines of one of the pages `learnt` was learnt from.
pub fn page_lines(page: &Page, learnt: &Learnt) -> Result<PageLines> {
    let colw = column_width(&page.runs, &learnt.profile).unwrap_or(learnt.colw);
    let images = media::merged_images(page);
    let page_faces = faces::page_faces(page, &learnt.profile, colw, &images);
    let profile = faces::with_second_faces(&learnt.profile, &page_faces)?;
    let mut house = learnt.house.clone();
    house.extend(page_faces.keys().map(|f| media::stem(f).to_owned()));
    let (hrules, vrules) = group::rules(&page.shapes, &[]);
    let mut lines = build(&page.runs, &profile, colw, &vrules);
    for line in &mut lines {
        line.obj = page.objects.get(&line.order).copied();
    }
    Ok(PageLines {
        num: page.num,
        colw,
        page_faces,
        profile,
        house,
        images,
        hrules,
        vrules,
        lines,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Drawn, Run};

    #[test]
    fn a_made_up_page_is_learnt_and_set_in_lines() {
        let prof = Profile::parse("body = '^Text$'\nbody_sizes = [14, 14]\n", "test").unwrap();
        let runs: Vec<Run> = (0..14)
            .map(|i| Run {
                x: 40.0,
                y: 100.0 + 16.0 * i as f64,
                w: 170.0,
                h: 16.0,
                fam: "Text".into(),
                size: 14,
                text: "made up words".into(),
                order: i,
                bold: false,
                glue: false,
            })
            .collect();
        let drawn = Drawn {
            text_object: 4,
            form: 0,
        };
        let page = Page {
            num: 1,
            width: 900.0,
            height: 1200.0,
            crop: [0.0, 0.0, 900.0, 1200.0],
            runs,
            images: Vec::new(),
            shapes: Vec::new(),
            objects: [(3, drawn)].into(),
            vertical: Vec::new(),
        };
        let learnt = learn(std::slice::from_ref(&page), &prof).unwrap();
        assert_eq!(learnt.colw, 170.0);
        assert_eq!(learnt.house, ["Text".to_owned()].into());
        let found = page_lines(&page, &learnt).unwrap();
        assert_eq!(found.lines.len(), 14);
        assert_eq!(found.lines[3].obj, Some(drawn));
        assert_eq!(found.lines[4].obj, None);
        assert_eq!(learn(&[], &prof).unwrap().colw, USUAL_COLUMN);
    }
}
