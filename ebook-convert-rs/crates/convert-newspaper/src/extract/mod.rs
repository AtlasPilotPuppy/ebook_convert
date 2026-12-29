//! PDF to pages of text runs, drawn shapes and images, using poppler tools in a private temporary folder.
//!
//! Coordinates are "units": PDF points x 1.5, from the top-left of the media box (what `pdftohtml -xml` prints
//! at its default zoom). Font sizes are in the same units.

mod pdfobj;
pub(crate) mod poppler;
pub mod stream;
mod svg;
mod words;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use rayon::prelude::*;

use crate::{py, Error, Result};

/// Units per PDF point.
pub const K: f64 = 1.5;
/// Pages read by one run of `pdftohtml` or `pdftotext`.
const SPAN: i64 = 16;
/// Tools run at once, at most.
const MAX_WORKERS: usize = 8;

/// `[x1, y1, x2, y2]`.
pub type Rect = [f64; 4];

/// A piece of text as `pdftohtml` cuts it.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    /// Left edge.
    pub x: f64,
    /// Top edge.
    pub y: f64,
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
    /// Font family without its subset prefix.
    pub fam: String,
    /// Font size.
    pub size: i64,
    /// The text, ligatures written out.
    pub text: String,
    /// Index of the text element on its page.
    pub order: usize,
    /// Bold by markup or by the family's name.
    pub bold: bool,
    /// The next run on the line carries on this run's last word.
    pub glue: bool,
}

/// A drawn path or rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    /// Its bounds, after clipping.
    pub rect: Rect,
    /// Outlined, rather than only filled.
    pub stroke: bool,
}

/// A line of type set on its side, mostly a picture credit.
#[derive(Debug, Clone, PartialEq)]
pub struct Vertical {
    /// Its bounds.
    pub rect: Rect,
    /// Its words, from the bottom up.
    pub text: String,
}

/// Which instructions draw a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Drawn {
    /// The text object (`BT`), counted from 1 in execution order; 0 outside any.
    pub text_object: u32,
    /// The object number of the form XObject drawing it, 0 for the page itself.
    pub form: u64,
}

/// What layout starts from.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    /// Page number, from 1.
    pub num: i64,
    /// Width in units.
    pub width: f64,
    /// Height in units.
    pub height: f64,
    /// The visible area.
    pub crop: Rect,
    /// Text, in `pdftohtml` order.
    pub runs: Vec<Run>,
    /// Pictures, in drawing order.
    pub images: Vec<Rect>,
    /// Shapes, in drawing order.
    pub shapes: Vec<Shape>,
    /// Run order to what draws it; empty when the content streams cannot be read.
    pub objects: BTreeMap<usize, Drawn>,
    /// Type set sideways.
    pub vertical: Vec<Vertical>,
}

/// A source of pages. Poppler is the one there is; another can be tried against the same parity tests.
pub trait Extractor {
    /// The pages asked for, in page order.
    fn load(&mut self) -> Result<Vec<Page>>;
}

/// The content streams, read only when first needed and given up for good at the first failure.
enum Content {
    Unread,
    Read(stream::Doc),
    Broken,
}

/// One PDF; extraction is done for the pages asked for and nothing else.
pub struct Document {
    pdf: PathBuf,
    /// Page to (media box, crop box) in PDF user space.
    boxes: BTreeMap<i64, (Rect, Rect)>,
    numbers: Vec<i64>,
    content: Content,
}

/// `[1,2,3,7]` to `[(1,3), (7,7)]`.
fn ranges(numbers: &[i64]) -> Vec<(i64, i64)> {
    let mut out: Vec<(i64, i64)> = Vec::new();
    for &n in numbers {
        match out.last_mut() {
            Some(last) if n == last.1 + 1 => last.1 = n,
            _ => out.push((n, n)),
        }
    }
    out
}

/// The ranges cut into the pieces one tool run reads.
fn spans(numbers: &[i64]) -> Vec<(i64, i64)> {
    ranges(numbers)
        .into_iter()
        .flat_map(|(first, last)| {
            (first..=last)
                .step_by(SPAN as usize)
                .map(move |a| (a, last.min(a + SPAN - 1)))
        })
        .collect()
}

impl Document {
    /// Reads the page boxes. `pages`: the page numbers wanted; `None` or none at all means every page.
    pub fn open(pdf: &Path, pages: Option<&[i64]>) -> Result<Self> {
        let pdf = std::fs::canonicalize(pdf).map_err(|e| Error::io("read", pdf, e))?;
        let boxes = poppler::page_boxes(&pdf)?;
        let mut numbers: Vec<i64> = match pages {
            Some(pages) if !pages.is_empty() => pages
                .iter()
                .copied()
                .filter(|n| boxes.contains_key(n))
                .collect(),
            _ => boxes.keys().copied().collect(),
        };
        numbers.sort_unstable();
        Ok(Document {
            pdf,
            boxes,
            numbers,
            content: Content::Unread,
        })
    }

    /// Which instructions draw each run; empty when the content cannot be read.
    fn objects(&mut self, num: i64, runs: &[Run]) -> BTreeMap<usize, Drawn> {
        match self.shows(num) {
            Ok(shows) => assign(runs, shows),
            // damaged, encrypted or unusual content streams: layout evidence still works
            Err(e) => {
                log::warn!("text objects are not used from page {num}: {e}");
                self.content = Content::Broken;
                BTreeMap::new()
            }
        }
    }

    /// Where text is drawn on a page, as `(y, x, drawn)` in units, sorted.
    fn shows(&mut self, num: i64) -> Result<Vec<(f64, f64, Drawn)>> {
        if matches!(self.content, Content::Unread) {
            self.content = Content::Read(stream::Doc::open(&self.pdf)?);
        }
        let Content::Read(doc) = &self.content else {
            return Err(Error::Content("given up on an earlier page"));
        };
        let media = self.boxes[&num].0;
        let mut shows: Vec<(f64, f64, Drawn)> = doc
            .shows(usize::try_from(num).unwrap_or(0))?
            .into_iter()
            .map(|s| {
                let drawn = Drawn {
                    text_object: s.text_object,
                    form: s.form,
                };
                ((media[3] - s.y) * K, (s.x - media[0]) * K, drawn)
            })
            .collect();
        shows.sort_by(|a, b| {
            py::order(a.0, b.0)
                .then_with(|| py::order(a.1, b.1))
                .then_with(|| (a.2.text_object, a.2.form).cmp(&(b.2.text_object, b.2.form)))
        });
        Ok(shows)
    }
}

/// Gives each run the text object that draws most of the text starting inside it.
fn assign(runs: &[Run], shows: Vec<(f64, f64, Drawn)>) -> BTreeMap<usize, Drawn> {
    let mut out = BTreeMap::new();
    for r in runs {
        let low = shows.partition_point(|s| s.0 < r.y + r.h * 0.4);
        let high = shows.partition_point(|s| s.0 <= r.y + r.h * 1.15);
        // counted in the order first seen, which decides between equal counts
        let mut hits: IndexMap<Drawn, usize> = IndexMap::new();
        for &(_, x, drawn) in shows.get(low..high).unwrap_or_default() {
            if r.x - 4.0 <= x && x < r.x + r.w {
                *hits.entry(drawn).or_default() += 1;
            }
        }
        let mut most: Option<(Drawn, usize)> = None;
        for (drawn, count) in hits {
            if most.is_none_or(|(_, best)| count > best) {
                most = Some((drawn, count));
            }
        }
        if let Some((drawn, _)) = most {
            out.insert(r.order, drawn);
        }
    }
    out
}

/// Runs `work` on every item, on the workers of the pool it is called in, and keeps the order.
fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    work: impl Fn(usize, &T) -> Result<R> + Sync + Send,
) -> Result<Vec<R>> {
    items
        .par_iter()
        .enumerate()
        .map(|(i, item)| work(i, item))
        .collect()
}

impl Extractor for Document {
    fn load(&mut self) -> Result<Vec<Page>> {
        let numbers = self.numbers.clone();
        let workers = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(MAX_WORKERS);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(workers)
            .build()
            .map_err(|e| Error::Tool {
                tool: "poppler".into(),
                reason: e.to_string(),
            })?;
        let work = poppler::private_folder()?;
        let spans = spans(&numbers);
        let mut runs = HashMap::new();
        let mut found = HashMap::new();
        let pdf = &self.pdf;
        let boxes = &self.boxes;
        // none of the three tools needs another's output, so they run side by side on the same workers
        let (texts, (bounds, drawn)) = pool.install(|| {
            rayon::join(
                || {
                    in_parallel(&spans, |i, &(first, last)| {
                        poppler::text_runs(pdf, first, last, &work.path().join(format!("t{i}")))
                    })
                },
                || {
                    rayon::join(
                        || {
                            in_parallel(&spans, |i, &(first, last)| {
                                let out = work.path().join(format!("w{i}.html"));
                                poppler::words(pdf, first, last, &out)
                            })
                        },
                        || {
                            in_parallel(&numbers, |_, n| {
                                let (media, crop) = boxes[n];
                                svg::graphics(pdf, *n, media, crop)
                            })
                        },
                    )
                },
            )
        });
        for part in texts? {
            runs.extend(part);
        }
        for part in bounds? {
            found.extend(part);
        }
        let drawn = drawn?;

        let mut out = Vec::with_capacity(numbers.len());
        for (&n, (shapes, images)) in numbers.iter().zip(drawn) {
            let (media, crop) = self.boxes[&n];
            let (width, height, all) = match runs.get(&n) {
                Some(page) => (page.width, page.height, page.runs.as_slice()),
                None => (
                    (media[2] - media[0]) * K,
                    (media[3] - media[1]) * K,
                    [].as_slice(),
                ),
            };
            let visible = [
                (crop[0] - media[0]) * K,
                (media[3] - crop[3]) * K,
                (crop[2] - media[0]) * K,
                (media[3] - crop[1]) * K,
            ];
            let mut kept: Vec<Run> = all
                .iter()
                .filter(|r| {
                    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                    visible[0] - 2.0 <= cx
                        && cx <= visible[2] + 2.0
                        && visible[1] - 2.0 <= cy
                        && cy <= visible[3] + 2.0
                })
                .cloned()
                .collect();
            let page_words = words::mend(found.get(&n).map(Vec::as_slice).unwrap_or_default());
            words::repair(&mut kept, &page_words);
            words::glue(&mut kept, &page_words);
            let (level, vertical) = words::sideways(kept);
            let objects = self.objects(n, &level);
            out.push(Page {
                num: n,
                width,
                height,
                crop: visible,
                runs: level,
                images,
                shapes,
                objects,
                vertical,
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_read_in_runs_of_sixteen() {
        assert_eq!(ranges(&[1, 2, 3, 7]), [(1, 3), (7, 7)]);
        assert_eq!(ranges(&[1, 1, 2]), [(1, 1), (1, 2)]);
        let numbers: Vec<i64> = (1..=40).chain([50]).collect();
        assert_eq!(spans(&numbers), [(1, 16), (17, 32), (33, 40), (50, 50)]);
    }

    fn run(order: usize) -> Run {
        Run {
            x: 10.0,
            y: 10.0,
            w: 100.0,
            h: 10.0,
            fam: String::new(),
            size: 10,
            text: "made up".into(),
            order,
            bold: false,
            glue: false,
        }
    }

    #[test]
    fn a_run_gets_the_text_object_first_seen_among_equals() {
        let drawn = |text_object| Drawn {
            text_object,
            form: 0,
        };
        let shows = vec![
            (15.0, 20.0, drawn(2)),
            (15.0, 30.0, drawn(1)),
            (16.0, 5.0, drawn(1)), // left of the run
            (16.0, 40.0, drawn(1)),
            (16.0, 50.0, drawn(2)),
            (40.0, 20.0, drawn(9)),
        ];
        assert_eq!(assign(&[run(3)], shows), [(3, drawn(2))].into());
    }

    /// Runs poppler on a synthetic page.
    #[test]
    fn a_made_up_pdf_is_extracted() {
        let ops = "BT /F1 12 Tf 60 700 Td (made up words) Tj ET\n\
                   0 0 0 RG 40 40 m 300 40 l S\n\
                   q 50 0 0 30 100 500 cm /I Do Q\n";
        let pdf = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R /Resources \
             << /Font << /F1 5 0 R >> /XObject << /I 6 0 R >> >> >>"
                .to_owned(),
            format!("<< /Length {} >>\nstream\n{ops}endstream", ops.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Bold >>".to_owned(),
            "<< /Type /XObject /Subtype /Image /Width 1 /Height 1 /ColorSpace /DeviceGray \
             /BitsPerComponent 8 /Length 1 >>\nstream\nA\nendstream"
                .to_owned(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (n, body) in pdf.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", n + 1).into_bytes());
        }
        let start = out.len();
        out.extend(format!("xref\n0 {}\n0000000000 65535 f \n", pdf.len() + 1).into_bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").into_bytes());
        }
        out.extend(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n",
                pdf.len() + 1
            )
            .into_bytes(),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("made.pdf");
        std::fs::write(&path, out).unwrap();

        let pages = Document::open(&path, None).unwrap().load().unwrap();
        assert_eq!(pages.len(), 1);
        let page = &pages[0];
        assert_eq!((page.width, page.height), (900.0, 1200.0));
        let text: Vec<&str> = page.runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, ["made up words"]);
        assert!(page.runs[0].bold);
        assert_eq!(
            page.objects
                .values()
                .next()
                .map(|d| (d.text_object, d.form)),
            Some((1, 0))
        );
        assert_eq!(page.images, [[150.0, 405.0, 225.0, 450.0]]);
        assert!(page.shapes.iter().any(|s| s.stroke));
        // a page that is not there is not asked for
        assert!(Document::open(&path, Some(&[2]))
            .unwrap()
            .load()
            .unwrap()
            .is_empty());
    }
}
