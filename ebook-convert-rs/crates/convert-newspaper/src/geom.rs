//! Boxes are [`Rect`]s, `[x1, y1, x2, y2]`, with `y` downwards.

use crate::extract::Rect;
use crate::py;

/// The area; none for a box turned inside out.
pub fn area(b: Rect) -> f64 {
    py::max(0.0, b[2] - b[0]) * py::max(0.0, b[3] - b[1])
}

/// What two boxes share; inside out where they share nothing.
pub fn intersection(a: Rect, b: Rect) -> Rect {
    [
        py::max(a[0], b[0]),
        py::max(a[1], b[1]),
        py::min(a[2], b[2]),
        py::min(a[3], b[3]),
    ]
}

/// The area two boxes share.
pub fn overlap(a: Rect, b: Rect) -> f64 {
    area(intersection(a, b))
}

/// The smallest box round all of them; `None` when there are none.
pub fn union(boxes: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    boxes.into_iter().reduce(|a, b| {
        [
            py::min(a[0], b[0]),
            py::min(a[1], b[1]),
            py::max(a[2], b[2]),
            py::max(a[3], b[3]),
        ]
    })
}

/// Whether the centre of `a` lies in `b`, or within `slack` of it.
pub fn centre_in(a: Rect, b: Rect, slack: f64) -> bool {
    let (cx, cy) = ((a[0] + a[2]) / 2.0, (a[1] + a[3]) / 2.0);
    b[0] - slack <= cx && cx <= b[2] + slack && b[1] - slack <= cy && cy <= b[3] + slack
}

/// How far the two run side by side along `x`; negative is the gap between them.
pub fn x_overlap(a: Rect, b: Rect) -> f64 {
    py::min(a[2], b[2]) - py::max(a[0], b[0])
}

/// The same along `y`.
pub fn y_overlap(a: Rect, b: Rect) -> f64 {
    py::min(a[3], b[3]) - py::max(a[1], b[1])
}

/// The gap along `x` plus the gap along `y`.
pub fn distance(a: Rect, b: Rect) -> f64 {
    py::max(0.0, -x_overlap(a, b)) + py::max(0.0, -y_overlap(a, b))
}

/// Shared area over covered area.
pub fn iou(a: Rect, b: Rect) -> f64 {
    let shared = overlap(a, b);
    if shared == 0.0 {
        return 0.0;
    }
    shared / (area(a) + area(b) - shared)
}

fn root(parent: &mut [usize], mut i: usize) -> usize {
    while parent[i] != i {
        parent[i] = parent[parent[i]];
        i = parent[i];
    }
    i
}

/// Indices of boxes that touch (within `pad`), grouped; groups in the order of their first box.
pub fn clusters(boxes: &[Rect], pad: f64) -> Vec<Vec<usize>> {
    let mut parent: Vec<usize> = (0..boxes.len()).collect();
    let mut order = parent.clone();
    order.sort_by(|&i, &j| py::order(boxes[i][1], boxes[j][1]));
    for (n, &i) in order.iter().enumerate() {
        let a = boxes[i];
        for &j in &order[n + 1..] {
            let b = boxes[j];
            if b[1] > a[3] + pad {
                break;
            }
            if b[0] <= a[2] + pad && a[0] <= b[2] + pad {
                let joined = root(&mut parent, i);
                let moved = root(&mut parent, j);
                parent[moved] = joined;
            }
        }
    }
    let mut out: indexmap::IndexMap<usize, Vec<usize>> = indexmap::IndexMap::new();
    for i in 0..boxes.len() {
        out.entry(root(&mut parent, i)).or_default().push(i);
    }
    out.into_values().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlaps_and_gaps() {
        let (a, b) = ([0.0, 0.0, 10.0, 10.0], [5.0, 20.0, 25.0, 30.0]);
        assert_eq!((x_overlap(a, b), y_overlap(a, b)), (5.0, -10.0));
        assert_eq!(distance(a, b), 10.0);
        assert_eq!(overlap(a, b), 0.0);
        assert_eq!(iou(a, a), 1.0);
        assert_eq!(iou(a, b), 0.0);
        assert_eq!(union([a, b]), Some([0.0, 0.0, 25.0, 30.0]));
        assert_eq!(union([]), None);
        assert!(centre_in(a, [6.0, 0.0, 9.0, 9.0], 1.0));
        assert!(!centre_in(a, [6.0, 0.0, 9.0, 9.0], 0.0));
    }

    #[test]
    fn boxes_that_touch_are_one_cluster_in_the_order_of_their_first() {
        let boxes = [
            [100.0, 50.0, 110.0, 60.0],
            [0.0, 0.0, 10.0, 10.0],
            [11.0, 5.0, 20.0, 15.0],
            [111.0, 40.0, 120.0, 49.0],
        ];
        assert_eq!(clusters(&boxes, 1.0), [vec![0, 3], vec![1, 2]]);
        assert_eq!(clusters(&boxes, 0.0).len(), 4);
    }
}
