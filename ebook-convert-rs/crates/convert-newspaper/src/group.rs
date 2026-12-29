//! A page's body lines grouped into stories from layout evidence alone: column alignment, ruled lines and boxes,
//! headlines, the PDF's drawing order and text objects, and how the text runs on from column to column.
//!
//! Lines are named by their place in the page's list of lines, headlines by their place in the list of headlines.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use indexmap::{IndexMap, IndexSet};

use crate::extract::{Drawn, Rect, Shape};
use crate::geom;
use crate::lines::Line;
use crate::pattern::Pattern;
use crate::py;

static STOP: LazyLock<Pattern> =
    LazyLock::new(|| Pattern::new(r#"[.!?:”\"’')\]■◆●…]$"#).expect("a constant pattern compiles"));

/// Whether the text ends as a sentence does.
pub fn stops(text: &str) -> bool {
    STOP.is_match(text)
}

/// Joins the strokes of one rule. `along` is the axis the rules run along, `across` the other: dotted and dashed
/// rules are many short strokes.
fn merged(mut strokes: Vec<Rect>, along: usize, across: usize) -> Vec<Rect> {
    let third = |s: &Rect| (s[across] / 3.0).round_ties_even();
    strokes
        .sort_by(|a, b| py::order(third(a), third(b)).then_with(|| py::order(a[along], b[along])));
    let mut out: Vec<Rect> = Vec::new();
    for s in strokes {
        match out.last_mut() {
            // strokes of one rule touch or nearly: two rules at one height in different columns do not
            Some(p)
                if (p[across] - s[across]).abs() <= 2.0
                    && s[along] - p[along + 2] <= 7.0
                    && p[along] - s[along + 2] <= 7.0 =>
            {
                p[along] = py::min(p[along], s[along]);
                p[along + 2] = py::max(p[along + 2], s[along + 2]);
            }
            _ => out.push(s),
        }
    }
    out
}

/// `(horizontal, vertical)` ruled lines from drawn shapes; boxed panels contribute their edges. A rule along the
/// border of a box in `exclude` (a picture or an advertisement) is part of it.
pub fn rules(shapes: &[Shape], exclude: &[Rect]) -> (Vec<Rect>, Vec<Rect>) {
    let (mut h, mut v) = (Vec::new(), Vec::new());
    for shape in shapes {
        let [x1, y1, x2, y2] = shape.rect;
        let (w, t) = (x2 - x1, y2 - y1);
        if t <= 6.0 && w >= 8.0 {
            h.push(shape.rect);
        } else if w <= 5.0 && t >= 8.0 {
            v.push(shape.rect);
        } else if w > 100.0 && t > 60.0 && shape.stroke {
            h.extend([[x1, y1, x2, y1], [x1, y2, x2, y2]]);
            v.extend([[x1, y1, x1, y2], [x2, y1, x2, y2]]);
        }
    }
    let keep = |s: &Rect| !exclude.iter().any(|&e| geom::centre_in(*s, e, 3.0));
    let mut h = merged(h, 0, 1);
    h.retain(|s| s[2] - s[0] >= 40.0 && keep(s));
    let mut v = merged(v, 1, 0);
    v.retain(|s| s[3] - s[1] >= 35.0 && keep(s));
    (h, v)
}

/// A byline: who a story is by.
#[derive(Debug, Clone, PartialEq)]
pub struct Byline {
    /// Its lines.
    pub lines: Vec<usize>,
    /// Their bounds.
    pub rect: Rect,
    /// What it says.
    pub text: String,
}

/// A headline with what belongs to it.
#[derive(Debug, Clone, PartialEq)]
pub struct Heading {
    /// The headline's lines.
    pub lines: Vec<usize>,
    /// Their bounds.
    pub rect: Rect,
    /// What it says.
    pub text: String,
    /// Its font size.
    pub size: i64,
    /// Decks under it, each a list of lines.
    pub decks: Vec<Vec<usize>>,
    /// Bylines under it.
    pub bylines: Vec<Byline>,
    /// Bottom of headline, deck and byline: rules above this are inside the story.
    pub end: f64,
    /// A jump head: text flows down the columns, and on under it from the next column's top.
    pub opens: bool,
}

/// Consecutive lines straight down one column. The bounds, order and object are those of the last
/// [`Frame::settle`].
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    /// Its lines.
    pub lines: Vec<usize>,
    /// The headline it sits under.
    pub head: Option<usize>,
    /// The column's left edge, indents aside.
    pub x: f64,
    /// Right edge.
    pub x2: f64,
    /// Top edge.
    pub y: f64,
    /// Bottom edge.
    pub y2: f64,
    /// Drawing order of its first run.
    pub order: usize,
    /// What draws most of its lines.
    pub obj: Option<Drawn>,
}

impl Frame {
    /// The frame of these lines, which must not be none.
    pub fn new(all: &[Line], lines: Vec<usize>) -> Self {
        let mut frame = Frame {
            lines,
            head: None,
            x: 0.0,
            x2: 0.0,
            y: 0.0,
            y2: 0.0,
            order: 0,
            obj: None,
        };
        frame.settle(all);
        frame
    }

    /// Works out the bounds, order and object from the lines.
    pub fn settle(&mut self, all: &[Line]) {
        let mine = || self.lines.iter().map(|&i| &all[i]);
        let Some(middle) = py::median_low(mine().map(|l| l.x)) else {
            return;
        };
        // the column edge, ignoring indents
        self.x = mine()
            .map(|l| l.x)
            .filter(|x| (x - middle).abs() <= 9.0)
            .reduce(py::min)
            .unwrap_or(middle);
        self.x2 = mine().map(|l| l.x2).reduce(py::max).unwrap_or_default();
        self.y = mine().map(|l| l.y).reduce(py::min).unwrap_or_default();
        self.y2 = mine().map(|l| l.y2).reduce(py::max).unwrap_or_default();
        self.order = mine().map(|l| l.order).min().unwrap_or_default();
        self.obj = py::most_common(mine().map(|l| (l.obj, 1))).flatten();
    }

    /// The middle, across.
    pub fn cx(&self) -> f64 {
        (self.x + self.x2) / 2.0
    }

    /// `[x1, y1, x2, y2]`.
    pub fn rect(&self) -> Rect {
        [self.x, self.y, self.x2, self.y2]
    }
}

/// A story: its headline and its columns in reading order.
#[derive(Debug, Clone, PartialEq)]
pub struct Story {
    /// Its headline.
    pub head: Option<usize>,
    /// Its columns.
    pub frames: Vec<Frame>,
}

/// Is a ruled line that reaches across `x` between `y1` and `y2`?
fn ruled(hrules: &[Rect], x: f64, y1: f64, y2: f64) -> bool {
    hrules
        .iter()
        .any(|h| h[0] - 4.0 <= x && x <= h[2] + 4.0 && y1 < h[1] && h[1] < y2)
}

/// Body lines into columns. `breaks` are boxes (headlines, bylines) that no column runs through.
pub fn make_frames(
    lines: &[Line],
    body: &[usize],
    colw: f64,
    hrules: &[Rect],
    breaks: &[Rect],
) -> Vec<Frame> {
    let mut sorted = body.to_vec();
    sorted.sort_by(|&i, &j| {
        py::order(lines[i].y, lines[j].y).then_with(|| py::order(lines[i].x, lines[j].x))
    });
    let mut columns: Vec<Vec<usize>> = Vec::new();
    for i in sorted {
        let line = &lines[i];
        let mut best: Option<((f64, f64), usize)> = None;
        for (n, column) in columns.iter().enumerate() {
            let last = &lines[column[column.len() - 1]];
            let dy = line.y - last.y;
            if !(0.35 * last.h() < dy && dy <= 2.6 * py::max(last.h(), line.h()))
                || line.size.abs_diff(last.size) as f64 > 1.5
            {
                continue;
            }
            let recent = || {
                column[column.len().saturating_sub(4)..]
                    .iter()
                    .map(|&k| &lines[k])
            };
            let left = recent().map(|l| l.x).reduce(py::min).unwrap_or(last.x);
            let right = recent().map(|l| l.x2).reduce(py::max).unwrap_or(last.x2);
            let aligned = (line.x - left).abs() <= 0.2 * colw;
            let inside = -0.2 * colw <= line.x - left
                && line.x - left <= 0.7 * colw
                && line.x2 <= py::max(right, left + colw) + 8.0;
            // after lines set around something
            let back = 0.0 < left - line.x
                && left - line.x <= 0.7 * colw
                && last.x2 <= line.x + colw + 8.0;
            if !(aligned || inside || back) || geom::x_overlap(line.rect(), last.rect()) <= 0.0 {
                continue;
            }
            let mid = (line.cx() + last.cx()) / 2.0;
            if ruled(
                hrules,
                mid,
                last.y + last.h() * 0.6,
                line.y + line.h() * 0.4,
            ) {
                continue;
            }
            if breaks.iter().any(|b| {
                let middle = (b[1] + b[3]) / 2.0;
                b[0] - 6.0 <= line.cx()
                    && line.cx() <= b[2] + 6.0
                    && last.y + last.h() * 0.5 < middle
                    && middle < line.y
            }) {
                continue;
            }
            let score = (dy, (line.x - left).abs());
            if best.is_none_or(|(least, _)| {
                py::order(score.0, least.0)
                    .then_with(|| py::order(score.1, least.1))
                    .is_lt()
            }) {
                best = Some((score, n));
            }
        }
        match best {
            Some((_, n)) => columns[n].push(i),
            None => columns.push(vec![i]),
        }
    }
    columns
        .into_iter()
        .map(|column| Frame::new(lines, column))
        .collect()
}

/// A headline set in the middle of several columns is narrower than its story: the columns that start level with
/// the ones under it, evenly to both sides, are its own, though the headline above spans them too.
pub fn centred_rows(headings: &[Heading], frames: &mut [Frame], colw: f64, hrules: &[Rect]) {
    for (i, m) in headings.iter().enumerate() {
        if m.rect[2] - m.rect[0] < 1.8 * colw {
            continue;
        }
        let under = frames
            .iter()
            .filter(|f| f.head == Some(i) && -4.0 <= f.y - m.rect[3] && f.y - m.rect[3] <= 130.0);
        let Some(top) = under.map(|f| f.y).reduce(py::min) else {
            continue;
        };
        let mut level: Vec<usize> = (0..frames.len())
            .filter(|&k| {
                let f = &frames[k];
                (f.y - top).abs() <= 8.0
                    && f.head
                        .is_none_or(|h| h == i || headings[h].rect[3] < m.rect[1])
            })
            .collect();
        level.sort_by(|&a, &b| py::order(frames[a].x, frames[b].x));
        // neighbouring columns only
        let mut rows: Vec<Vec<usize>> = vec![Vec::new()];
        for k in level {
            let apart = rows
                .last()
                .and_then(|row| row.last())
                .is_some_and(|&p| frames[k].x - frames[p].x > 1.4 * colw);
            if apart {
                rows.push(Vec::new());
            }
            if let Some(row) = rows.last_mut() {
                row.push(k);
            }
        }
        for row in rows {
            if !row.iter().any(|&k| frames[k].head == Some(i)) {
                continue;
            }
            let left = frames[row[0]].x;
            let Some(right) = row.iter().map(|&k| frames[k].x2).reduce(py::max) else {
                continue;
            };
            let even = (left + right - m.rect[0] - m.rect[2]).abs() <= 0.6 * colw;
            let other = headings.iter().enumerate().any(|(n, k)| {
                n != i
                    && m.rect[1] < k.rect[1]
                    && k.rect[1] < top
                    && py::min(k.rect[2], right) > py::max(k.rect[0], left)
            });
            if even && !other {
                for k in row {
                    let f = &mut frames[k];
                    let cx = f.cx();
                    if !hrules.iter().any(|h| {
                        h[0] - 4.0 <= cx && cx <= h[2] + 4.0 && m.rect[3] < h[1] && h[1] < f.y - 2.0
                    }) {
                        f.head = Some(i);
                    }
                }
            }
        }
    }
}

/// Columns joined into stories, never two headlines in one.
struct Joined {
    parent: Vec<usize>,
    heads: Vec<BTreeSet<usize>>,
}

impl Joined {
    fn find(&mut self, mut i: usize) -> usize {
        while self.parent[i] != i {
            self.parent[i] = self.parent[self.parent[i]];
            i = self.parent[i];
        }
        i
    }

    fn link(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b && self.heads[a].union(&self.heads[b]).count() <= 1 {
            self.parent[b] = a;
            let moved = self.heads[b].clone();
            self.heads[a].extend(moved);
        }
    }
}

/// The page being grouped.
struct Page<'a> {
    lines: &'a [Line],
    headings: &'a [Heading],
    colw: f64,
    hrules: &'a [Rect],
    vrules: &'a [Rect],
}

impl Page<'_> {
    /// Is there a rule, at `x` between a headline's end (`top`) and `y`, that divides stories?
    fn separates(&self, frames: &[Frame], x: f64, top: f64, y: f64) -> bool {
        self.hrules.iter().any(|h| {
            if !(h[0] - 4.0 <= x && x <= h[2] + 4.0 && top + 2.0 < h[1] && h[1] < y - 2.0) {
                return false;
            }
            // a short rule with no story text above it only sets the headline off from its story
            h[2] - h[0] > 1.35 * self.colw
                || frames
                    .iter()
                    .any(|f| top - 4.0 <= f.y && f.y < h[1] && f.x - 6.0 <= x && x <= f.x2 + 6.0)
        })
    }

    fn head_between(&self, x: f64, y1: f64, y2: f64) -> bool {
        self.headings.iter().any(|m| {
            m.rect[0] - 8.0 <= x
                && x <= m.rect[2] + 8.0
                && y1 - 2.0 <= m.rect[1]
                && m.rect[3] <= y2 + 6.0
        })
    }

    /// The headline each column sits under, or that its text object names.
    fn name_columns(&self, frames: &mut [Frame]) {
        // which headlines each text object draws
        let mut titled: IndexMap<Drawn, IndexSet<usize>> = IndexMap::new();
        for (i, m) in self.headings.iter().enumerate() {
            for &l in &m.lines {
                if let Some(obj) = self.lines[l].obj {
                    titled.entry(obj).or_default().insert(i);
                }
            }
        }

        // 1. the headline a column sits under, if nothing printed comes between them
        for k in 0..frames.len() {
            let f = &frames[k];
            let under = self.headings.iter().enumerate().filter(|(_, m)| {
                ((m.rect[0] - 8.0 <= f.cx() && f.cx() <= m.rect[2] + 8.0)
                    || geom::x_overlap(m.rect, f.rect()) > 0.35 * self.colw)
                    && m.rect[1] < f.y
                    && m.rect[3] <= f.y + 6.0
                    && !self.separates(frames, f.cx(), m.end, f.y + 4.0)
            });
            let lowest = py::first_max(under, |a, b| py::order(a.1.rect[3], b.1.rect[3]));
            if let Some((i, _)) = lowest {
                frames[k].head = Some(i);
            }
        }
        // a text object that draws exactly one headline names its columns
        for k in 0..frames.len() {
            let f = &frames[k];
            if f.head.is_some() {
                continue;
            }
            let Some(named) = f.obj.and_then(|obj| titled.get(&obj)) else {
                continue;
            };
            let (1, Some(&i)) = (named.len(), named.first()) else {
                continue;
            };
            let m = &self.headings[i];
            // a jump head names what follows it: its own column below, and columns further right
            let before = m.opens
                && (f.x < m.rect[0] - 0.5 * self.colw
                    || (f.x < m.rect[0] + 0.5 * self.colw && f.y < m.rect[1]));
            if !before && !self.separates(frames, f.cx(), m.end, f.y) {
                frames[k].head = Some(i);
            }
        }
    }

    /// Where `b` could follow `a` down a column (the gap) or in the next column (how well), if at all.
    fn follows(&self, frames: &[Frame], i: usize, j: usize) -> Option<Follows> {
        let (a, b, colw) = (&frames[i], &frames[j], self.colw);
        let drawn =
            a.order.abs_diff(b.order) <= a.lines.len() + 2 && a.obj == b.obj && a.obj.is_some();
        if (a.x - b.x).abs() <= colw * 0.3 && b.y >= a.y2 - 4.0 && b.y > a.y {
            // b below a in one column
            let clear = !self.hrules.iter().any(|h| {
                h[0] - 4.0 <= a.cx()
                    && a.cx() <= h[2] + 4.0
                    && a.y2 - 4.0 < h[1]
                    && h[1] < b.y + 4.0
            });
            let nearest = !frames.iter().enumerate().any(|(k, c)| {
                k != i
                    && k != j
                    && (c.x - a.x).abs() <= colw * 0.3
                    && a.y2 - 4.0 <= c.y
                    && c.y < b.y
            });
            let free = clear && nearest && !self.head_between(a.cx(), a.y2 - 4.0, b.y + 4.0);
            return free.then_some(Follows::Below(b.y - a.y2));
        }
        if !(colw * 0.6 < b.x - a.x && b.x - a.x < colw * 1.8) {
            return None;
        }
        // b in the next column to the right
        let first = &self.lines[*b.lines.first()?];
        let last = &self.lines[*a.lines.last()?];
        // another part opens below a: that one, not a, runs on to the next column
        if self.headings.iter().any(|m| {
            m.opens
                && m.rect[0] - 8.0 <= a.cx()
                && a.cx() <= m.rect[0] + colw
                && m.rect[1] >= a.y2 - 4.0
        }) {
            return None;
        }
        // b begins a part of its own
        if self.headings.iter().any(|m| {
            m.opens
                && (m.rect[0] - b.x).abs() <= 0.3 * colw
                && -4.0 <= b.y - m.rect[3]
                && b.y - m.rect[3] <= 4.0 * first.h()
        }) {
            return None;
        }
        // where the two stand side by side
        let (mut top, mut bottom) = (py::max(a.y, b.y), py::min(a.y2, b.y2));
        if bottom - top < 40.0 {
            (top, bottom) = (py::min(a.y, b.y), py::max(a.y2, b.y2));
        }
        if self.vrules.iter().any(|v| {
            a.x2 - 4.0 <= v[0]
                && v[0] <= b.x + 4.0
                && py::min(v[3], bottom) - py::max(v[1], top) > 40.0
        }) {
            return None;
        }
        let (lo, hi) = (py::min(a.y, b.y), py::max(a.y, b.y));
        // a rule across both columns puts them in different bands
        if self
            .hrules
            .iter()
            .any(|h| h[0] <= a.cx() && h[2] >= b.cx() && lo + 3.0 < h[1] && h[1] < hi - 3.0)
        {
            return None;
        }
        let open_end = !stops(&last.text);
        let runs_on = open_end && (py::starts_lower(&first.text) || last.text.ends_with('-'));
        let indented = first.x - b.x >= 6.0;
        let flush = !indented && last.x2 >= a.x2 - 10.0; // no new paragraph at the break
        let score = 3 * i32::from(runs_on) + 2 * i32::from(drawn) + i32::from(flush)
            - 2 * i32::from(!runs_on && indented && !drawn);
        (runs_on || drawn || (flush && open_end))
            .then_some(Follows::Beside(-score, (a.y - b.y).abs()))
    }

    /// Columns of one text object belong together when nothing says they sit under different headlines.
    fn link_objects(&self, frames: &[Frame], joined: &mut Joined) {
        let mut same: IndexMap<Drawn, Vec<usize>> = IndexMap::new();
        for (i, f) in frames.iter().enumerate() {
            if let Some(obj) = f.obj {
                same.entry(obj).or_default().push(i);
            }
        }
        for members in same.values() {
            let named: BTreeSet<usize> = members.iter().filter_map(|&i| frames[i].head).collect();
            let groups: Vec<Option<usize>> = match named.len() {
                0 => vec![None],
                _ => named.iter().copied().map(Some).collect(),
            };
            for head in groups {
                let mine: Vec<usize> = members
                    .iter()
                    .copied()
                    .filter(|&i| named.len() <= 1 || frames[i].head == head)
                    .collect();
                for &i in mine.iter().skip(1) {
                    let (a, b) = (&frames[mine[0]], &frames[i]);
                    let (lo, hi) = (py::min(a.y, b.y), py::max(a.y, b.y));
                    if !self.hrules.iter().any(|r| {
                        r[0] <= py::min(a.cx(), b.cx())
                            && r[2] >= py::max(a.cx(), b.cx())
                            && lo + 3.0 < r[1]
                            && r[1] < hi - 3.0
                            && r[2] - r[0] > 1.35 * self.colw
                    }) {
                        joined.link(mine[0], i);
                    }
                }
            }
        }
    }

    /// Joins columns into stories, strongest evidence first.
    fn join_columns(&self, frames: &[Frame]) -> Joined {
        let mut joined = Joined {
            parent: (0..frames.len()).collect(),
            heads: frames
                .iter()
                .map(|f| f.head.into_iter().collect())
                .collect(),
        };
        let mut stacked: Vec<(f64, usize, usize)> = Vec::new();
        let mut beside: Vec<(i32, f64, usize, usize)> = Vec::new();
        for i in 0..frames.len() {
            for j in 0..frames.len() {
                if i == j {
                    continue;
                }
                match self.follows(frames, i, j) {
                    Some(Follows::Below(gap)) => stacked.push((gap, i, j)),
                    Some(Follows::Beside(rank, apart)) => beside.push((rank, apart, i, j)),
                    None => {}
                }
            }
        }
        self.link_objects(frames, &mut joined);
        stacked.sort_by(|a, b| py::order(a.0, b.0).then_with(|| (a.1, a.2).cmp(&(b.1, b.2))));
        for (_, i, j) in stacked {
            joined.link(i, j);
        }
        // one column runs on into one column
        let (mut taken_from, mut taken_to) = (BTreeSet::new(), BTreeSet::new());
        beside.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| py::order(a.1, b.1))
                .then_with(|| (a.2, a.3).cmp(&(b.2, b.3)))
        });
        for (_, _, i, j) in beside {
            if !taken_from.contains(&i)
                && !taken_to.contains(&j)
                && joined.find(i) != joined.find(j)
            {
                joined.link(i, j);
                if joined.find(i) == joined.find(j) {
                    taken_from.insert(i);
                    taken_to.insert(j);
                }
            }
        }
        joined
    }

    /// Names each story.
    fn stories(&self, frames: Vec<Frame>, mut joined: Joined) -> Vec<Story> {
        #[derive(Hash, PartialEq, Eq)]
        enum Key {
            Head(usize),
            Loose(usize),
        }

        let mut together: IndexMap<usize, Vec<usize>> = IndexMap::new();
        for i in 0..frames.len() {
            together.entry(joined.find(i)).or_default().push(i);
        }
        let mut by_head: IndexMap<Key, Vec<usize>> = IndexMap::new();
        let mut loose: Vec<Vec<usize>> = Vec::new();
        for (root, members) in together {
            match joined.heads[root].first() {
                Some(&head) => by_head.entry(Key::Head(head)).or_default().extend(members),
                None => loose.push(members),
            }
        }
        let left = |members: &[usize]| {
            members
                .iter()
                .map(|&i| frames[i].x)
                .reduce(py::min)
                .unwrap_or_default()
        };
        // a headline set beside its story, or one whose story starts in another column
        loose.sort_by(|a, b| py::order(left(a), left(b)));
        for members in loose {
            let x = left(&members);
            let y = members
                .iter()
                .map(|&i| frames[i].y)
                .reduce(py::min)
                .unwrap_or_default();
            let near = self.headings.iter().enumerate().filter(|&(i, m)| {
                !by_head.contains_key(&Key::Head(i))
                    && m.rect[0] < x
                    && m.rect[1] < y + 70.0
                    && y - m.end < 500.0
                    && x - m.rect[2] < 1.2 * self.colw
                    && !self.separates(&frames, x + self.colw / 2.0, m.end, y)
            });
            let furthest = py::first_max(near, |a, b| {
                py::order(a.1.rect[0], b.1.rect[0])
                    .then_with(|| py::order(a.1.rect[1], b.1.rect[1]))
            });
            let key = match furthest {
                Some((i, _)) => Key::Head(i),
                None => Key::Loose(members[0]),
            };
            by_head.entry(key).or_default().extend(members);
        }

        let mut out: Vec<Story> = by_head
            .into_iter()
            .map(|(key, members)| Story {
                head: match key {
                    Key::Head(i) => Some(i),
                    Key::Loose(_) => None,
                },
                frames: reading_order(
                    members.iter().map(|&i| frames[i].clone()).collect(),
                    self.colw,
                ),
            })
            .collect();
        sort_stories(&mut out);
        out
    }
}

enum Follows {
    /// Further down the same column, by this gap.
    Below(f64),
    /// In the next column: the negated score, then the difference in height.
    Beside(i32, f64),
}

/// By where each story's first column starts, top to bottom then left to right.
pub fn sort_stories(stories: &mut [Story]) {
    stories.sort_by(|a, b| match (a.frames.first(), b.frames.first()) {
        (Some(a), Some(b)) => py::order(a.y, b.y).then_with(|| py::order(a.x, b.x)),
        (a, b) => a.is_some().cmp(&b.is_some()),
    });
}

/// The stories of a page, each with its columns in reading order.
pub fn group(
    lines: &[Line],
    headings: &[Heading],
    body: &[usize],
    colw: f64,
    hrules: &[Rect],
    vrules: &[Rect],
) -> Vec<Story> {
    let mut breaks: Vec<Rect> = headings.iter().map(|h| h.rect).collect();
    breaks.extend(
        headings
            .iter()
            .flat_map(|h| h.bylines.iter().map(|b| b.rect)),
    );
    let mut frames = make_frames(lines, body, colw, hrules, &breaks);
    frames.sort_by_key(|f| f.order);
    let page = Page {
        lines,
        headings,
        colw,
        hrules,
        vrules,
    };
    page.name_columns(&mut frames);
    centred_rows(headings, &mut frames, colw, hrules);
    let joined = page.join_columns(&frames);
    page.stories(frames, joined)
}

/// Columns left to right, each top to bottom.
pub fn reading_order(mut frames: Vec<Frame>, colw: f64) -> Vec<Frame> {
    frames.sort_by(|a, b| py::order(a.x, b.x));
    let mut column = 0;
    let mut edge: Option<f64> = None;
    let mut keyed: Vec<(usize, Frame)> = Vec::with_capacity(frames.len());
    for f in frames {
        match edge {
            None => edge = Some(f.x),
            Some(at) if f.x - at > colw * 0.5 => {
                column += 1;
                edge = Some(f.x);
            }
            Some(_) => {}
        }
        keyed.push((column, f));
    }
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| py::order(a.1.y, b.1.y)));
    keyed.into_iter().map(|(_, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Run;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn built(runs: &[Run]) -> Vec<Line> {
        build(runs, &profile(), 170.0, &[])
    }

    fn headline(lines: &mut Vec<Line>, mut r: Run, size: i64) -> Heading {
        (r.fam, r.size, r.h) = ("Head".into(), size, size as f64 + 2.0);
        let line = built(&[r]).remove(0);
        lines.push(line.clone());
        Heading {
            lines: vec![lines.len() - 1],
            rect: line.rect(),
            text: line.text,
            size,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: line.y2,
            opens: false,
        }
    }

    fn bare(rect: Rect) -> Heading {
        Heading {
            lines: Vec::new(),
            rect,
            text: "A MADE UP HEADLINE".into(),
            size: 40,
            decks: Vec::new(),
            bylines: Vec::new(),
            end: rect[3],
            opens: false,
        }
    }

    fn column(x: f64, top: f64, rows: u32, order: usize, ending: &str) -> Vec<Run> {
        (0..rows)
            .map(|i| {
                let text = format!("words of line {i} run on {ending}");
                let mut r = run(x, top + 16.0 * f64::from(i), &text, 170.0);
                r.order = order + i as usize;
                r
            })
            .collect()
    }

    fn every(lines: &[Line]) -> Vec<usize> {
        (0..lines.len()).collect()
    }

    #[test]
    fn two_columns_under_one_headline() {
        let mut runs = column(0.0, 100.0, 5, 0, "and");
        runs.extend(column(190.0, 100.0, 5, 100, "and"));
        let mut lines = built(&runs);
        let body = every(&lines);
        let head = headline(
            &mut lines,
            run(0.0, 40.0, "A HEADLINE ACROSS BOTH", 360.0),
            30,
        );
        let stories = group(&lines, &[head], &body, 170.0, &[], &[]);
        assert_eq!(stories.len(), 1);
        let lefts: Vec<f64> = stories[0].frames.iter().map(|f| f.x).collect();
        assert_eq!(lefts, [0.0, 190.0]);
    }

    #[test]
    fn a_wide_rule_divides_stories() {
        let mut runs = column(0.0, 100.0, 4, 100, "no more.");
        runs.extend(column(0.0, 300.0, 4, 300, "no more."));
        let mut lines = built(&runs);
        let body = every(&lines);
        let head = headline(&mut lines, run(0.0, 40.0, "THE UPPER HEADLINE", 300.0), 30);
        let rule = [0.0, 220.0, 500.0, 221.0];
        let stories = group(&lines, &[head], &body, 170.0, &[rule], &[]);
        let mut headed: Vec<bool> = stories.iter().map(|s| s.head.is_some()).collect();
        headed.sort_unstable();
        assert_eq!(headed, [false, true]);
    }

    #[test]
    fn a_jump_head_opens_a_part_and_the_columns_run_on_under_it() {
        let mut runs = column(0.0, 100.0, 20, 0, "and");
        runs.extend(column(190.0, 100.0, 5, 100, "and"));
        runs.extend(column(190.0, 220.0, 12, 200, "and"));
        runs.extend(column(380.0, 100.0, 20, 300, "and"));
        let mut lines = built(&runs);
        let body = every(&lines);
        let mut first = headline(&mut lines, run(0.0, 80.0, "FIRST PART", 90.0), 16);
        let mut second = headline(&mut lines, run(190.0, 195.0, "SECOND PART", 90.0), 16);
        (first.opens, second.opens) = (true, true);
        let stories = group(&lines, &[first, second], &body, 170.0, &[], &[]);
        let found: Vec<(Option<usize>, Vec<f64>)> = stories
            .iter()
            .map(|s| {
                let mut lefts: Vec<f64> = s.frames.iter().map(|f| f.x).collect();
                lefts.dedup();
                (s.head, lefts)
            })
            .collect();
        assert_eq!(
            found,
            [(Some(0), vec![0.0, 190.0]), (Some(1), vec![190.0, 380.0])]
        );
    }

    #[test]
    fn columns_level_with_a_centred_headline_are_its_own() {
        let head = bare([125.0, 40.0, 615.0, 80.0]);
        let lines = built(&[
            run(0.0, 90.0, "words of the story", 170.0),
            run(190.0, 90.0, "words of the story", 170.0),
            run(380.0, 90.0, "words of the story", 170.0),
            run(570.0, 90.0, "words of the story", 170.0),
        ]);
        // the lines are one height apart across, so build each a frame of its own
        let mut frames: Vec<Frame> = (0..4).map(|i| Frame::new(&lines, vec![i])).collect();
        (frames[1].head, frames[2].head) = (Some(0), Some(0));
        centred_rows(&[head], &mut frames, 170.0, &[]);
        assert!(frames.iter().all(|f| f.head == Some(0)));
    }

    #[test]
    fn rules_at_one_height_in_two_columns_stay_apart() {
        let fill = |rect| Shape {
            rect,
            stroke: false,
        };
        let shapes = [
            fill([200.0, 50.0, 300.0, 51.0]),
            fill([0.0, 51.0, 100.0, 52.0]),
        ];
        let mut spans: Vec<(f64, f64)> =
            rules(&shapes, &[]).0.iter().map(|h| (h[0], h[2])).collect();
        spans.sort_by(|a, b| py::order(a.0, b.0));
        assert_eq!(spans, [(0.0, 100.0), (200.0, 300.0)]);
    }

    #[test]
    fn dashes_are_one_rule_and_a_box_has_four() {
        let shape = |rect, stroke| Shape { rect, stroke };
        let dashes: Vec<Shape> = (0..6)
            .map(|i| {
                let x = 10.0 * f64::from(i);
                shape([x, 20.0, x + 9.0, 21.0], true)
            })
            .collect();
        assert_eq!(rules(&dashes, &[]).0, [[0.0, 20.0, 59.0, 21.0]]);
        let boxed = [shape([0.0, 0.0, 200.0, 100.0], true)];
        let (h, v) = rules(&boxed, &[]);
        assert_eq!((h.len(), v.len()), (2, 2));
        assert_eq!(rules(&[shape(boxed[0].rect, false)], &[]).0.len(), 0);
        // along the border of a picture
        assert_eq!(rules(&dashes, &[[0.0, 0.0, 60.0, 40.0]]).0.len(), 0);
    }

    #[test]
    fn a_frame_takes_the_column_edge_and_the_first_seen_object() {
        let mut lines = built(&column(100.0, 0.0, 4, 5, "and"));
        lines[0].x = 120.0; // an indent
        let drawn = |text_object| {
            Some(Drawn {
                text_object,
                form: 0,
            })
        };
        (lines[0].obj, lines[1].obj) = (drawn(2), drawn(1));
        (lines[2].obj, lines[3].obj) = (drawn(1), drawn(2));
        let frame = Frame::new(&lines, vec![0, 1, 2, 3]);
        assert_eq!((frame.x, frame.order, frame.obj), (100.0, 5, drawn(2)));
    }

    #[test]
    fn columns_are_read_left_to_right_each_down() {
        let lines = built(&[
            run(200.0, 0.0, "c", 100.0),
            run(0.0, 100.0, "b", 100.0),
            run(9.0, 0.0, "a", 100.0),
        ]);
        let frames = every(&lines)
            .into_iter()
            .map(|i| Frame::new(&lines, vec![i]))
            .collect();
        let read: Vec<&str> = reading_order(frames, 170.0)
            .iter()
            .map(|f| lines[f.lines[0]].text.as_str())
            .collect();
        assert_eq!(read, ["a", "b", "c"]);
    }

    /// A PDF can name any font size.
    #[test]
    fn sizes_far_apart_do_not_overflow() {
        let mut lines = built(&column(0.0, 0.0, 2, 0, "and"));
        (lines[0].size, lines[1].size) = (i64::MIN, i64::MAX);
        assert_eq!(make_frames(&lines, &[0, 1], 170.0, &[], &[]).len(), 2);
    }

    #[test]
    fn a_sentence_stops_at_its_mark() {
        assert!(stops("it ends here.") && stops("(as said)") && stops("so it goes\u{201d}"));
        assert!(!stops("it goes on-") && !stops(""));
    }
}
