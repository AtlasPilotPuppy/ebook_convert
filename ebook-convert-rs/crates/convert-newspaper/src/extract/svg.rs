//! Drawn shapes and pictures of a page, from `pdftocairo`'s SVG (which draws from the crop box).

use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;
use roxmltree::{Node, NodeId};

use super::poppler::{self, attribute};
use super::{Rect, Shape, K};
use crate::{py, Error, Result};

const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";
/// Deepest nesting of elements and references followed.
const MAX_DEPTH: u32 = 14;
/// Elements visited and path points looked at, on one page. References can draw references many times over.
const MAX_WORK: u64 = 200_000_000;
/// Shapes and pictures kept from one page.
const MAX_ITEMS: usize = 2_000_000;

/// `[a b c d e f]` of an SVG `matrix(...)`.
type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Apply `b`, then `a`.
fn compose(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn bad(reason: &str) -> Error {
    Error::Output {
        tool: "pdftocairo",
        reason: reason.to_owned(),
    }
}

/// The first `matrix(...)` of a `transform` value.
fn matrix(value: Option<&str>) -> Result<Option<Matrix>> {
    let Some((_, rest)) = value.and_then(|v| v.split_once("matrix(")) else {
        return Ok(None);
    };
    let Some((inside, _)) = rest.split_once(')') else {
        return Ok(None);
    };
    let values = inside
        .split(',')
        .map(py::float)
        .collect::<Option<Vec<f64>>>()
        .ok_or_else(|| bad("a matrix that is not numbers"))?;
    let six = values.get(..6).and_then(|v| Matrix::try_from(v).ok());
    six.map(Some).ok_or_else(|| bad("a short matrix"))
}

/// Smallest and largest of the values.
fn extent(mut values: impl Iterator<Item = f64>) -> (f64, f64) {
    let first = values.next().unwrap_or(0.0);
    values.fold((first, first), |(low, high), v| {
        (py::min(low, v), py::max(high, v))
    })
}

/// The box around points, and what is needed to move it without looking at them all again.
struct Outline {
    points: Vec<(f64, f64)>,
    x: (f64, f64),
    y: (f64, f64),
}

impl Outline {
    fn new(points: Vec<(f64, f64)>) -> Self {
        let x = extent(points.iter().map(|p| p.0));
        let y = extent(points.iter().map(|p| p.1));
        Outline { points, x, y }
    }

    fn bounds(&self, m: Matrix) -> Rect {
        // no turn or skew, the usual case: the corners are enough
        let (x, y) = if m[1] == 0.0 && m[2] == 0.0 {
            let (a, b) = (m[0] * self.x.0 + m[4], m[0] * self.x.1 + m[4]);
            let (c, d) = (m[3] * self.y.0 + m[5], m[3] * self.y.1 + m[5]);
            (
                (py::min(a, b), py::max(a, b)),
                (py::min(c, d), py::max(c, d)),
            )
        } else {
            (
                extent(self.points.iter().map(|&(x, y)| m[0] * x + m[2] * y + m[4])),
                extent(self.points.iter().map(|&(x, y)| m[1] * x + m[3] * y + m[5])),
            )
        };
        [x.0, y.0, x.1, y.1]
    }
}

/// The points of path data as `pdftocairo` writes it: commands and numbers separated by spaces.
fn path_points(d: &str) -> Result<Vec<(f64, f64)>> {
    let numbers = py::split(d)
        .filter(|v| v.chars().next_back() <= Some('9'))
        .map(py::float)
        .collect::<Option<Vec<f64>>>()
        .ok_or_else(|| bad("a path that is not commands and numbers"))?;
    Ok(numbers
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&[x, y]| (x, y))
        .collect())
}

/// The id in `url(#id)...`.
fn clip_reference(value: &str) -> Option<&str> {
    let (id, _) = value.strip_prefix("url(#")?.split_once(')')?;
    (!id.is_empty()).then_some(id)
}

/// A clip path: its points and its own transform.
struct Clip {
    outline: Outline,
    transform: Matrix,
}

struct Walk<'a, 'input> {
    ids: HashMap<&'a str, Node<'a, 'input>>,
    clips: HashMap<NodeId, Option<Rc<Clip>>>,
    /// From the crop box's corner to the media box's.
    dx: f64,
    dy: f64,
    work: u64,
    shapes: Vec<Shape>,
    images: Vec<Rect>,
}

impl<'a, 'input> Walk<'a, 'input> {
    fn charge(&mut self, amount: usize) -> Result<()> {
        self.work = self.work.saturating_add(amount as u64);
        if self.work > MAX_WORK || self.shapes.len() + self.images.len() > MAX_ITEMS {
            return Err(bad("a page draws too much"));
        }
        Ok(())
    }

    /// Clips a box and moves it to units from the media box's corner.
    fn place(&self, b: Rect, clip: Option<Rect>) -> Option<Rect> {
        let [mut x1, mut y1, mut x2, mut y2] = b;
        if let Some(c) = clip {
            (x1, y1) = (py::max(x1, c[0]), py::max(y1, c[1]));
            (x2, y2) = (py::min(x2, c[2]), py::min(y2, c[3]));
        }
        if x2 < x1 || y2 < y1 {
            return None;
        }
        Some([
            (x1 + self.dx) * K,
            (y1 + self.dy) * K,
            (x2 + self.dx) * K,
            (y2 + self.dy) * K,
        ])
    }

    fn clip(&mut self, target: Node<'a, 'input>) -> Result<Option<Rc<Clip>>> {
        if let Some(found) = self.clips.get(&target.id()) {
            return Ok(found.clone());
        }
        let mut points = Vec::new();
        for c in target.descendants().filter(Node::is_element) {
            self.charge(1)?;
            if let Some(d) = attribute(c, "d").filter(|d| !d.is_empty()) {
                let found = path_points(d)?;
                self.charge(found.len())?;
                points.extend(found);
            }
        }
        let clip = if points.is_empty() {
            None
        } else {
            Some(Rc::new(Clip {
                outline: Outline::new(points),
                transform: matrix(attribute(target, "transform"))?.unwrap_or(IDENTITY),
            }))
        };
        self.clips.insert(target.id(), clip.clone());
        Ok(clip)
    }

    fn walk(
        &mut self,
        element: Node<'a, 'input>,
        mut m: Matrix,
        mut clip: Option<Rect>,
        depth: u32,
    ) -> Result<()> {
        if !element.is_element() || depth > MAX_DEPTH {
            return Ok(());
        }
        self.charge(1)?;
        let tag = element.tag_name().name();
        if matches!(tag, "defs" | "clipPath" | "mask" | "filter") {
            return Ok(());
        }
        if let Some(t) = matrix(attribute(element, "transform"))? {
            m = compose(m, t);
        }
        let reference = attribute(element, "clip-path").and_then(clip_reference);
        if let Some(&target) = reference.and_then(|id| self.ids.get(id)) {
            if let Some(found) = self.clip(target)? {
                if !(found.transform == IDENTITY || m[1] == 0.0 && m[2] == 0.0) {
                    self.charge(found.outline.points.len())?;
                }
                let b = found.outline.bounds(compose(m, found.transform));
                clip = Some(match clip {
                    None => b,
                    Some(c) => [
                        py::max(c[0], b[0]),
                        py::max(c[1], b[1]),
                        py::min(c[2], b[2]),
                        py::min(c[3], b[3]),
                    ],
                });
            }
        }
        let number = |name: &str| match attribute(element, name) {
            None => Ok(0.0),
            Some(value) => py::float(value).ok_or_else(|| bad("an attribute that is not a number")),
        };
        match tag {
            "use" => {
                let href = element
                    .attribute((XLINK, "href"))
                    .filter(|v| !v.is_empty())
                    .or_else(|| attribute(element, "href"))
                    .unwrap_or("");
                let mut rest = href.chars();
                rest.next();
                let href = rest.as_str();
                if let Some(&target) = self.ids.get(href) {
                    if !href.starts_with("glyph") {
                        let moved = [1.0, 0.0, 0.0, 1.0, number("x")?, number("y")?];
                        self.walk(target, compose(m, moved), clip, depth + 1)?;
                    }
                }
                return Ok(());
            }
            "image" => {
                let (w, h) = (number("width")?, number("height")?);
                let corners = Outline::new(vec![(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)]);
                if let Some(found) = self.place(corners.bounds(m), clip) {
                    self.images.push(found);
                }
                return Ok(());
            }
            "path" | "rect" => self.shape(element, tag, m, clip, number)?,
            _ => {}
        }
        for child in element.children() {
            // most of a page is letters drawn as glyphs: they are neither shapes nor pictures
            let name = child.tag_name();
            let glyph = child.is_element()
                && name.namespace() == Some(SVG)
                && name.name() == "use"
                && child
                    .attribute((XLINK, "href"))
                    .is_some_and(|h| h.starts_with("#glyph"));
            if !glyph {
                self.walk(child, m, clip, depth + 1)?;
            }
        }
        Ok(())
    }

    fn shape(
        &mut self,
        element: Node,
        tag: &str,
        m: Matrix,
        clip: Option<Rect>,
        number: impl Fn(&str) -> Result<f64>,
    ) -> Result<()> {
        static STROKE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"stroke:\s*(rgb|#)").expect("a fixed pattern"));
        static WHITE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"fill:\s*rgb\(100%,\s*100%,\s*100%\)").expect("a fixed pattern")
        });
        let value = |name| attribute(element, name).unwrap_or("");
        let style = format!(
            "{} fill:{} stroke:{}",
            value("style"),
            value("fill"),
            value("stroke")
        );
        let stroke = STROKE.is_match(&style);
        if WHITE.is_match(&style) && !stroke {
            return Ok(());
        }
        let parts = if tag == "rect" {
            let (x, y) = (number("x")?, number("y")?);
            let (w, h) = (number("width")?, number("height")?);
            vec![vec![(x, y), (x + w, y), (x, y + h), (x + w, y + h)]]
        } else {
            // one path often draws several separate rules: take each piece on its own
            value("d")
                .split('M')
                .map(path_points)
                .collect::<Result<_>>()?
        };
        for points in parts {
            self.charge(points.len() + 1)?;
            if !points.iter().any(|p| *p != points[0]) {
                continue;
            }
            if let Some(rect) = self.place(Outline::new(points).bounds(m), clip) {
                self.shapes.push(Shape { rect, stroke });
            }
        }
        Ok(())
    }
}

/// Shapes and pictures of an SVG drawing whose origin is the crop box's top-left corner.
fn read(svg: &str, media: Rect, crop: Rect) -> Result<(Vec<Shape>, Vec<Rect>)> {
    let document =
        roxmltree::Document::parse(svg).map_err(|e| bad(&format!("not XML at {}", e.pos())))?;
    let root = document.root_element();
    let mut walk = Walk {
        ids: root
            .descendants()
            .filter_map(|e| Some((attribute(e, "id").filter(|id| !id.is_empty())?, e)))
            .collect(),
        clips: HashMap::new(),
        dx: crop[0] - media[0],
        dy: media[3] - crop[3],
        work: 0,
        shapes: Vec::new(),
        images: Vec::new(),
    };
    // group paint is inherited by paths that carry none of their own
    walk.walk(root, IDENTITY, None, 0)?;
    Ok((walk.shapes, walk.images))
}

/// Shapes and pictures of one page.
pub(super) fn graphics(
    pdf: &Path,
    page: i64,
    media: Rect,
    crop: Rect,
) -> Result<(Vec<Shape>, Vec<Rect>)> {
    static DATA: LazyLock<regex::bytes::Regex> = LazyLock::new(|| {
        regex::bytes::Regex::new(r#"(?-u)href="data:[^"]*""#).expect("a fixed pattern")
    });
    let svg = poppler::page_svg(pdf, page)?;
    // the pictures themselves are not needed
    let svg = DATA.replace_all(&svg, &br#"href="""#[..]);
    read(&String::from_utf8_lossy(&svg), media, crop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draw(body: &str) -> (Vec<Shape>, Vec<Rect>) {
        let svg = format!(r#"<svg xmlns="{SVG}" xmlns:xlink="{XLINK}">{body}</svg>"#);
        read(&svg, [0.0, 0.0, 600.0, 800.0], [10.0, 0.0, 600.0, 780.0]).unwrap()
    }

    fn rects(shapes: &[Shape]) -> Vec<(Rect, bool)> {
        shapes.iter().map(|s| (s.rect, s.stroke)).collect()
    }

    #[test]
    fn each_piece_of_a_path_is_a_shape() {
        let (shapes, _) =
            draw(r#"<path style="stroke:rgb(0%,0%,0%)" d="M 0 0 L 10 0 M 0 4 L 10 4 Z M 5 5"/>"#);
        assert_eq!(
            rects(&shapes),
            [
                ([15.0, 30.0, 30.0, 30.0], true),
                ([15.0, 36.0, 30.0, 36.0], true)
            ]
        );
    }

    #[test]
    fn white_fills_are_not_shapes_and_paint_is_read_from_attributes() {
        let (shapes, _) = draw(
            r#"<rect fill="rgb(100%, 100%, 100%)" x="1" y="1" width="2" height="2"/>
               <rect fill="rgb(0%,0%,0%)" x="1" y="1" width="2" height="2"/>"#,
        );
        assert_eq!(rects(&shapes), [([16.5, 31.5, 19.5, 34.5], false)]);
    }

    #[test]
    fn transforms_clips_and_references_apply() {
        let (shapes, images) = draw(
            r##"<defs><clipPath id="c"><path d="M 0 0 L 20 0 L 20 20 Z"/></clipPath>
                 <image id="p" width="100" height="100"/><g id="glyph-1"/></defs>
               <g transform="matrix(2,0,0,2,0,0)">
                 <g clip-path="url(#c)"><use xlink:href="#p" x="5" y="5"/></g>
                 <use xlink:href="#glyph-1"/>
               </g>
               <image transform="matrix(0,1,-1,0,50,0)" width="10" height="4"/>"##,
        );
        assert!(shapes.is_empty());
        assert_eq!(images, [[30.0, 45.0, 75.0, 90.0], [84.0, 30.0, 90.0, 45.0]]);
    }

    #[test]
    fn references_that_multiply_are_stopped_by_depth_and_work() {
        let mut body = String::from("<defs>");
        for level in 0..16 {
            body.push_str(&format!("<g id=\"g{level}\">"));
            for _ in 0..8 {
                body.push_str(&format!("<use href=\"#g{}\"/>", level + 1));
            }
            body.push_str("</g>");
        }
        body.push_str("</defs><use href=\"#g0\"/>");
        // depth 14 alone allows 8^7 visits of this; it ends, and soon
        let (shapes, images) = draw(&body);
        assert!(shapes.is_empty() && images.is_empty());
        let mut walk = Walk {
            ids: HashMap::new(),
            clips: HashMap::new(),
            dx: 0.0,
            dy: 0.0,
            work: MAX_WORK,
            shapes: Vec::new(),
            images: Vec::new(),
        };
        assert!(walk.charge(1).is_err());
    }
}
