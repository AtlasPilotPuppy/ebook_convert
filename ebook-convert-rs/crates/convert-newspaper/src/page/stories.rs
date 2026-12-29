//! A page's stories after grouping: pointers given to them, the columns a carried story takes, headlines adopted,
//! and the text set in paragraphs.

use std::collections::HashSet;

use crate::extract::Rect;
use crate::geom;
use crate::group::{reading_order, stops, Heading, Story};
use crate::lines::{join, stack, text_of, Line};
use crate::profile::Profile;
use crate::py;

/// A story and the pointers that belong to it: `(page label, words of the pointer line)`.
#[derive(Debug, Clone)]
pub(super) struct Told {
    pub story: Story,
    /// "Continued on".
    pub out: Option<(String, String)>,
    /// "Continued from".
    pub into: Option<(String, String)>,
}

impl From<Story> for Told {
    fn from(story: Story) -> Self {
        Told {
            story,
            out: None,
            into: None,
        }
    }
}

/// A paragraph of a story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    /// What it says.
    pub text: String,
    /// Whether it is a subheading.
    pub sub: bool,
}

/// `statistics.mode` of the lines' left edges, subheadings aside; of the fallback where there is no other line.
fn left_edge(lines: &[Line], named: &[usize], fallback: f64) -> f64 {
    let edges = named
        .iter()
        .map(|&i| &lines[i])
        .filter(|l| !l.sub)
        .map(|l| (l.x.round_ties_even() as i64, 1));
    py::most_common(edges).map_or(fallback.round_ties_even(), |x| x as f64)
}

/// One column as paragraphs, each with its first line: a first-line indent or a gap starts a paragraph.
fn paragraphs(lines: &[Line], column: &[usize]) -> Vec<(Paragraph, usize)> {
    let Some(&top) = column.first() else {
        return Vec::new();
    };
    let left = left_edge(lines, column, lines[top].x);
    let mut ordered = column.to_vec();
    ordered.sort_by(|&i, &j| {
        py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
    });
    let mut out: Vec<(Paragraph, usize)> = Vec::new();
    let mut current = String::new();
    let mut first = top;
    let mut previous: Option<usize> = None;
    let done = |text: &mut String, first: usize, out: &mut Vec<(Paragraph, usize)>| {
        let text = std::mem::take(text);
        out.push((Paragraph { text, sub: false }, first));
    };
    for i in ordered {
        let l = &lines[i];
        if l.sub {
            if !current.is_empty() {
                done(&mut current, first, &mut out);
            }
            match out.last_mut() {
                Some((last, _)) if last.sub && previous.is_some_and(|p| lines[p].sub) => {
                    last.text = join(&last.text, &l.text);
                }
                _ => out.push((
                    Paragraph {
                        text: l.text.clone(),
                        sub: true,
                    },
                    i,
                )),
            }
            current.clear();
            previous = Some(i);
            continue;
        }
        let in_from = l.x - left;
        let indented =
            (5.0..=45.0).contains(&in_from) && previous.is_none_or(|p| l.x - lines[p].x >= 5.0);
        let gap = previous.is_some_and(|p| l.y - lines[p].y2 > 0.8 * l.h());
        if !current.is_empty() && (indented || (gap && stops(&current))) {
            done(&mut current, first, &mut out);
        }
        if current.is_empty() {
            first = i;
        }
        current = join(&current, &l.text);
        previous = Some(i);
    }
    if !current.is_empty() {
        done(&mut current, first, &mut out);
    }
    out
}

/// A story's paragraphs, and each of its lines with the paragraph it is in, in reading order.
pub(super) fn story_paragraphs(
    lines: &[Line],
    story: &Story,
) -> (Vec<Paragraph>, Vec<(usize, usize)>) {
    let mut paras: Vec<Paragraph> = Vec::new();
    let mut placed = Vec::new();
    for f in &story.frames {
        let mut found = paragraphs(lines, &f.lines);
        let left = left_edge(lines, &f.lines, f.x);
        let starts: Vec<usize> = found.iter().map(|&(_, first)| first).collect();
        let mut base = paras.len() as i64;
        let runs_over = match (found.first(), paras.last()) {
            (Some((next, at)), Some(last)) if !next.sub && !last.sub => {
                let indented = (5.0..=45.0).contains(&(lines[*at].x - left));
                py::starts_lower(&next.text)
                    || (!stops(&last.text) && !(indented && last.text.ends_with(',')))
            }
            _ => false,
        };
        if runs_over {
            let (next, _) = found.remove(0);
            if let Some(last) = paras.last_mut() {
                *last = Paragraph {
                    text: join(&last.text, &next.text),
                    sub: false,
                };
                base -= 1;
            }
        }
        paras.extend(found.into_iter().map(|(p, _)| p));
        let mut current = 0i64;
        let mut ordered = f.lines.clone();
        ordered.sort_by(|&i, &j| {
            py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
        });
        for i in ordered {
            if let Some(n) = starts.iter().rposition(|&first| first == i) {
                current = n as i64;
            }
            placed.push((i, (base + current).max(0) as usize));
        }
    }
    (paras, placed)
}

/// A story carried over to this page may go on in columns that begin lower, under its pictures. When its column
/// runs to the foot of the page, it takes the columns to its right that have no headline and no rule across them.
pub(super) fn carried_columns(
    stories: &mut Vec<Told>,
    headings: &[Heading],
    height: f64,
    colw: f64,
    hrules: &[Rect],
) {
    let wide: Vec<&Rect> = hrules
        .iter()
        .filter(|h| h[2] - h[0] > 1.35 * colw)
        .collect();
    let mut at = 0;
    while at < stories.len() {
        let s = &stories[at];
        let (Some(head), Some(_), Some(first)) = (s.story.head, &s.into, s.story.frames.first())
        else {
            at += 1;
            continue;
        };
        let first_x = first.x;
        let head = headings[head].rect;
        let lowest = s.story.frames.iter().map(|f| f.y2).reduce(py::max);
        if lowest.is_some_and(|y2| y2 < 0.9 * height) {
            at += 1;
            continue;
        }
        let mut other = 0;
        while other < stories.len() {
            let t = &stories[other];
            let takes = other != at && t.story.head.is_none() && t.into.is_none() && {
                let top = t.story.frames.iter().map(|f| f.y).reduce(py::min);
                let left = t.story.frames.iter().map(|f| f.x).reduce(py::min);
                match (top, left, t.story.frames.first()) {
                    (Some(top), Some(left), Some(frame)) => {
                        let cx = frame.cx();
                        left > first_x + 0.5 * colw
                            && top > head[1]
                            && !wide
                                .iter()
                                .any(|h| h[0] <= cx && cx <= h[2] && head[3] < h[1] && h[1] < top)
                    }
                    _ => false,
                }
            };
            if !takes {
                other += 1;
                continue;
            }
            let taken = stories.remove(other);
            if other < at {
                at -= 1;
            }
            let story = &mut stories[at].story;
            let mut frames = std::mem::take(&mut story.frames);
            frames.extend(taken.story.frames);
            story.frames = reading_order(frames, colw);
        }
        at += 1;
    }
}

/// On a page of continuations a jump head has every column of its ruled region: the columns to its right that have
/// no headline, short of the next headline and of any wide rule.
pub(super) fn jumped_columns(
    stories: &mut Vec<Told>,
    headings: &[Heading],
    colw: f64,
    hrules: &[Rect],
) {
    let wide: Vec<&Rect> = hrules
        .iter()
        .filter(|h| h[2] - h[0] > 1.35 * colw)
        .collect();
    let ruled = |x: f64, a: f64, b: f64| {
        wide.iter().any(|h| {
            h[0] <= x && x <= h[2] && py::min(a, b) + 2.0 < h[1] && h[1] < py::max(a, b) - 2.0
        })
    };
    let mut at = 0;
    while at < stories.len() {
        let s = &stories[at];
        let (Some(named), Some(_)) = (s.story.head, &s.into) else {
            at += 1;
            continue;
        };
        let head = headings[named].rect;
        let mine = |t: &Told| {
            t.story.frames.iter().all(|f| {
                if f.x < head[0] + 0.5 * colw
                    || ruled(f.cx(), head[3], f.y)
                    || ruled(f.cx(), head[1], f.y)
                {
                    return false;
                }
                // past another headline the columns are that one's
                !headings.iter().enumerate().any(|(n, m)| {
                    n != named
                        && head[0] + 0.5 * colw < m.rect[0]
                        && m.rect[0] <= f.x + 0.5 * colw
                        && m.rect[1] <= f.y2
                        && !ruled(f.cx(), m.rect[3], f.y)
                })
            })
        };
        let more: Vec<usize> = (0..stories.len())
            .filter(|&n| {
                let t = &stories[n];
                n != at && t.story.head.is_none() && t.into.is_none() && mine(t)
            })
            .collect();
        if !more.is_empty() {
            let mut frames = Vec::new();
            for &n in more.iter().rev() {
                let taken = stories.remove(n);
                frames.splice(0..0, taken.story.frames);
                if n < at {
                    at -= 1;
                }
            }
            // they follow what the head already has
            stories[at].story.frames.extend(reading_order(frames, colw));
        }
        at += 1;
    }
}

/// The blocks of large type that no story has and that are not drawn twice over themselves.
fn display_blocks(
    lines: &[Line],
    named: &[usize],
    used: &HashSet<usize>,
    profile: &Profile,
) -> Vec<Vec<usize>> {
    let display: Vec<usize> = named
        .iter()
        .copied()
        .filter(|&i| lines[i].size as f64 >= profile.head_min)
        .collect();
    // type drawn twice over itself, as outlined lettering is: what is read from it is debris
    let doubled = |i: usize| {
        let l = &lines[i];
        display.iter().any(|&o| {
            o != i && geom::overlap(lines[o].rect(), l.rect()) > 0.4 * geom::area(l.rect())
        })
    };
    let large: Vec<usize> = display
        .iter()
        .copied()
        .filter(|&i| {
            let l = &lines[i];
            !used.contains(&i)
                && l.text.chars().filter(|&c| py::is_alpha(c)).count() >= 3
                && !profile.drop.is_match(&l.fam)
                && !super::kinds::is_pull(l, profile)
        })
        .collect();
    let mut blocks = stack(lines, &large, 0.7, |a, b| a.size.abs_diff(b.size) <= 2);
    blocks.retain(|b| !b.iter().any(|&i| doubled(i)));
    blocks
}

/// A long column group with no headline takes the large type set straight above it, whatever its face. A story
/// with a "continued from" line has its own. The headlines adopted are added to `headings`.
pub(super) fn adopt_headlines(
    stories: &mut [Told],
    headings: &mut Vec<Heading>,
    lines: &[Line],
    named: &[usize],
    profile: &Profile,
    colw: f64,
    hrules: &[Rect],
) {
    let open: Vec<usize> = (0..stories.len())
        .filter(|&n| stories[n].into.is_none())
        .collect();
    let mut used = HashSet::new();
    for &n in &open {
        let story = &stories[n].story;
        used.extend(story.frames.iter().flat_map(|f| f.lines.iter().copied()));
        if let Some(h) = story.head {
            used.extend(&headings[h].lines);
            used.extend(headings[h].decks.iter().flatten());
        }
    }
    let mut blocks = display_blocks(lines, named, &used, profile);
    for &n in &open {
        let story = &stories[n].story;
        let said: usize = story
            .frames
            .iter()
            .flat_map(|f| &f.lines)
            .map(|&i| py::length(&lines[i].text))
            .sum();
        if story.head.is_some() || said < 600 {
            continue;
        }
        let Some(first) = story.frames.first() else {
            continue;
        };
        let Some(span) = geom::union(story.frames.iter().map(|f| f.rect())) else {
            continue;
        };
        let near = blocks.iter().enumerate().filter_map(|(at, block)| {
            let rect = geom::union(block.iter().map(|&i| lines[i].rect()))?;
            let text = text_of(lines, block);
            let gap = first.y - rect[3];
            let across = 0.5 * py::min(rect[2] - rect[0], first.x2 - first.x);
            if !((-5.0..=200.0).contains(&gap)
                && geom::x_overlap(rect, span) > across
                && rect[0] >= span[0] - 0.5 * colw)
                || py::length(&text) > 150
                || text.starts_with(['“', '"'])
            {
                return None;
            }
            let cx = first.cx();
            let ruled = hrules.iter().any(|h| {
                h[0] <= cx
                    && cx <= h[2]
                    && rect[3] < h[1]
                    && h[1] < first.y - 2.0
                    && h[2] - h[0] > 1.35 * colw
            });
            let crossed = open.iter().filter(|&&t| t != n).any(|&t| {
                stories[t].story.frames.iter().any(|f| {
                    f.x - 6.0 <= cx && cx <= f.x2 + 6.0 && rect[3] < f.y && f.y < first.y - 2.0
                })
            });
            (!ruled && !crossed).then_some((gap, at, rect, text))
        });
        let Some((_, at, rect, text)) = py::first_min(near, |a, b| py::order(a.0, b.0)) else {
            continue;
        };
        let block = blocks.remove(at);
        let size = block
            .iter()
            .map(|&i| lines[i].size)
            .max()
            .unwrap_or_default();
        stories[n].story.head = Some(headings.len());
        headings.push(Heading {
            lines: block,
            rect,
            text,
            size,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: rect[3],
            opens: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::group::{group, make_frames};
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn built(runs: &[Run]) -> Vec<Line> {
        build(runs, &profile(), 170.0, &[])
    }

    fn column(x: f64, top: f64, rows: u32, order: usize, text: &str) -> Vec<Run> {
        (0..rows)
            .map(|i| {
                let mut r = run(x, top + 16.0 * f64::from(i), text, 170.0);
                r.order = order + i as usize;
                r
            })
            .collect()
    }

    fn head(rect: Rect) -> Heading {
        Heading {
            lines: Vec::new(),
            rect,
            text: "A MADE UP HEADLINE".into(),
            size: 30,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: rect[3],
            opens: false,
        }
    }

    fn told(lines: &[Line], at: usize, head: Option<usize>) -> Told {
        let frames = make_frames(lines, &[at], 170.0, &[], &[]);
        Story { head, frames }.into()
    }

    #[test]
    fn an_indent_starts_a_paragraph_and_a_sentence_runs_over_columns() {
        let mut runs = vec![
            run(0.0, 0.0, "one paragraph of", 170.0),
            run(0.0, 16.0, "two lines.", 170.0),
            run(10.0, 32.0, "another that goes", 160.0),
        ];
        runs.push(run(190.0, 0.0, "on in the next column.", 170.0));
        let lines = built(&runs);
        let order: Vec<usize> = (0..lines.len()).collect();
        let second = order.iter().copied().find(|&i| lines[i].x > 100.0).unwrap();
        let first: Vec<usize> = order.iter().copied().filter(|&i| i != second).collect();
        let story = Story {
            head: None,
            frames: vec![
                crate::group::Frame::new(&lines, first),
                crate::group::Frame::new(&lines, vec![second]),
            ],
        };
        let (paras, placed) = story_paragraphs(&lines, &story);
        let texts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "one paragraph of two lines.",
                "another that goes on in the next column."
            ]
        );
        assert_eq!(placed.last(), Some(&(second, 1)));
    }

    #[test]
    fn a_jump_head_has_the_headless_columns_of_its_ruled_region() {
        let lines = built(&[
            run(0.0, 150.0, "words of the story", 170.0),
            run(190.0, 110.0, "words of the story", 170.0),
            run(190.0, 500.0, "words of the story", 170.0),
        ]);
        let at = |y: f64, x: f64| {
            (0..lines.len())
                .find(|&i| lines[i].y == y && lines[i].x == x)
                .unwrap()
        };
        let headings = [head([0.0, 100.0, 170.0, 140.0])];
        let mut jumped = told(&lines, at(150.0, 0.0), Some(0));
        jumped.into = Some(("1".into(), String::new()));
        let mut stories = vec![
            jumped,
            told(&lines, at(110.0, 190.0), None),
            told(&lines, at(500.0, 190.0), None),
        ];
        jumped_columns(
            &mut stories,
            &headings,
            170.0,
            &[[0.0, 400.0, 900.0, 401.0]],
        );
        assert_eq!(stories.len(), 2);
        let lefts: Vec<f64> = stories[0].story.frames.iter().map(|f| f.x).collect();
        assert_eq!(lefts, [0.0, 190.0]);
    }

    #[test]
    fn a_carried_story_takes_the_columns_that_start_under_its_pictures() {
        let mut runs = column(0.0, 100.0, 50, 0, "text of the first column");
        runs.extend(column(190.0, 500.0, 20, 100, "text of the next column"));
        let lines = built(&runs);
        let side = |left: bool| {
            (0..lines.len())
                .filter(|&i| (lines[i].x < 100.0) == left)
                .collect::<Vec<_>>()
        };
        let headings = [head([0.0, 50.0, 170.0, 80.0])];
        let story = |named: Vec<usize>, head| Story {
            head,
            frames: make_frames(&lines, &named, 170.0, &[], &[]),
        };
        let mut jumped: Told = story(side(true), Some(0)).into();
        jumped.into = Some(("A1".into(), String::new()));
        let mut stories = vec![jumped, story(side(false), None).into()];
        let rule = [[0.0, 400.0, 500.0, 401.0]];
        carried_columns(&mut stories, &headings, 900.0, 170.0, &rule);
        assert_eq!(stories.len(), 2);
        carried_columns(&mut stories, &headings, 900.0, 170.0, &[]);
        assert_eq!(stories.len(), 1);
        let lefts: Vec<f64> = stories[0].story.frames.iter().map(|f| f.x).collect();
        assert_eq!(lefts, [0.0, 190.0]);
    }

    #[test]
    fn a_long_column_takes_the_large_type_over_it() {
        let mut runs = column(
            0.0,
            100.0,
            20,
            0,
            "plenty of words in this line of the story",
        );
        let title = |x: f64, y: f64, text: &str, w: f64| {
            let mut r = run(x, y, text, w);
            (r.fam, r.size, r.h) = ("Fancy".into(), 30, 32.0);
            r
        };
        runs.push(title(0.0, 50.0, "Decorated title", 160.0));
        for (doubled, adopted) in [(false, true), (true, false)] {
            let mut runs = runs.clone();
            if doubled {
                runs.push(title(2.0, 51.0, "Decrated tile", 150.0));
            }
            let lines = built(&runs);
            let named: Vec<usize> = (0..lines.len()).collect();
            let body: Vec<usize> = named
                .iter()
                .copied()
                .filter(|&i| lines[i].size == 14)
                .collect();
            let mut stories: Vec<Told> = group(&lines, &[], &body, 170.0, &[], &[])
                .into_iter()
                .map(Told::from)
                .collect();
            let mut headings = Vec::new();
            adopt_headlines(
                &mut stories,
                &mut headings,
                &lines,
                &named,
                &profile(),
                170.0,
                &[],
            );
            assert_eq!(stories[0].story.head.is_some(), adopted);
            if adopted {
                assert_eq!(headings[0].text, "Decorated title");
            }
        }
    }
}
