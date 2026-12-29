//! Boxes of listings, charts and other graphics that are not story text.

use super::is_story;
use crate::extract::{Page, Rect};
use crate::geom;
use crate::lines::Line;
use crate::profile::Profile;
use crate::py;

/// More paths than this and drawings are not looked for.
const MOST_PATHS: usize = 20_000;

/// The boxes of tables and graphics among the lines named and the page's drawn paths.
pub fn tables(
    page: &Page,
    lines: &[Line],
    named: &[usize],
    ads: &[Rect],
    photos: &[Rect],
    profile: &Profile,
) -> Vec<Rect> {
    let total = page.width * page.height;
    let free: Vec<&Line> = named
        .iter()
        .map(|&i| &lines[i])
        .filter(|l| !ads.iter().any(|&a| geom::centre_in(l.rect(), a, 0.0)))
        .collect();
    let tabular = |l: &Line| {
        if profile.drop.is_match(&l.fam) {
            return true;
        }
        let solid = || l.text.chars().filter(|&c| c != ' ');
        !is_story(l, profile)
            && l.size as f64 <= profile.body_sizes.1 + 1.0
            && solid().filter(|&c| py::is_digit(c)).count() as f64 > 0.3 * solid().count() as f64
    };
    let rows: Vec<Rect> = free
        .iter()
        .filter(|l| tabular(l))
        .map(|l| l.rect())
        .collect();
    let mut found: Vec<Rect> = Vec::new();
    for group in geom::clusters(&rows, 14.0) {
        if let Some(rect) = geom::union(group.iter().map(|&i| rows[i])) {
            if group.len() >= 8 && geom::area(rect) > 0.008 * total {
                found.push(rect);
            }
        }
    }
    // drawings: many small paths close together
    let paths: Vec<Rect> = page
        .shapes
        .iter()
        .map(|s| s.rect)
        .filter(|s| {
            s[2] - s[0] < 250.0
                && s[3] - s[1] < 250.0
                && (s[2] - s[0] > 1.0 || s[3] - s[1] > 1.0)
                && !(s[3] - s[1] <= 6.0 && s[2] - s[0] >= 60.0)
        })
        .filter(|&p| {
            !ads.iter()
                .chain(photos)
                .any(|&a| geom::centre_in(p, a, 0.0))
        })
        .filter(|p| !(page.num == 1 && p[3] < 0.17 * page.height))
        .collect();
    if paths.len() < MOST_PATHS {
        let story: Vec<Rect> = free
            .iter()
            .filter(|l| is_story(l, profile))
            .map(|l| l.rect())
            .collect();
        for group in geom::clusters(&paths, 8.0) {
            let Some(rect) = geom::union(group.iter().map(|&i| paths[i])) else {
                continue;
            };
            if group.len() >= 40
                && rect[2] - rect[0] > 130.0
                && rect[3] - rect[1] > 90.0
                && story
                    .iter()
                    .filter(|&&l| geom::centre_in(l, rect, 0.0))
                    .count()
                    < 4
            {
                found.push(rect);
            }
        }
    }
    // those that overlap are one, the joined box going to the end
    loop {
        let Some(group) = geom::clusters(&found, 0.0)
            .into_iter()
            .find(|g| g.len() > 1)
        else {
            return found;
        };
        let Some(joined) = geom::union(group.iter().map(|&i| found[i])) else {
            return found;
        };
        let mut at = 0;
        found.retain(|_| {
            at += 1;
            !group.contains(&(at - 1))
        });
        found.push(joined);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{Run, Shape};
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    #[test]
    fn rows_of_figures_and_close_paths_are_tables() {
        let rows: Vec<Run> = (0..10)
            .map(|i| {
                let mut r = run(0.0, 14.0 * f64::from(i), "12 34 56 78 90", 200.0);
                r.fam = "Figures".into();
                r
            })
            .collect();
        let shapes = (0..48)
            .map(|i| {
                let (x, y) = (
                    600.0 + 22.0 * f64::from(i % 8),
                    600.0 + 20.0 * f64::from(i / 8),
                );
                Shape {
                    rect: [x, y, x + 18.0, y + 16.0],
                    stroke: true,
                }
            })
            .collect();
        let prof = profile();
        let lines = build(&rows, &prof, 170.0, &[]);
        let named: Vec<usize> = (0..lines.len()).collect();
        let page = Page {
            num: 2,
            width: 900.0,
            height: 1200.0,
            crop: [0.0, 0.0, 900.0, 1200.0],
            runs: Vec::new(),
            images: Vec::new(),
            shapes,
            objects: Default::default(),
            vertical: Vec::new(),
        };
        let found = tables(&page, &lines, &named, &[], &[], &prof);
        assert_eq!(
            found,
            [[0.0, 0.0, 200.0, 142.0], [600.0, 600.0, 772.0, 716.0]]
        );
    }
}
