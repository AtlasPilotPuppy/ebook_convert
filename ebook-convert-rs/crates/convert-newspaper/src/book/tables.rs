//! A table is kept as a real table only if it rebuilds cleanly and a second extractor agrees, else as a picture.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::LazyLock;

use crate::extract::{poppler, Rect, Run, K};
use crate::pattern::Pattern;
use crate::{py, Result};

/// Tables of one page the second extractor is asked about, at most: each is a run of a tool, and no page prints
/// this many. Those beyond are pictures.
const MAX_CHECKS: usize = 200;

/// A table rebuilt as rows.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Table {
    /// Where it is, in units, its column headings included.
    pub rect: Rect,
    /// The column headings.
    pub header: Vec<String>,
    /// The cells.
    pub rows: Vec<Vec<String>>,
    /// The words above the headings; may be empty.
    pub title: String,
}

fn numeric(text: &str) -> bool {
    static NUMERIC: LazyLock<Pattern> = LazyLock::new(|| {
        Pattern::new(r"^[\s$€£+\-–−—]*\d[\d,.\s]*%?$|^[–—-]+$|^\.\.\.$")
            .expect("a constant pattern compiles")
    });
    NUMERIC.is_match(py::strip(text))
}

fn middle(run: &Run) -> f64 {
    run.y + run.h / 2.0
}

/// Runs grouped into printed lines, each from left to right.
fn rows_of<'a>(runs: impl IntoIterator<Item = &'a Run>) -> Vec<Vec<&'a Run>> {
    let mut sorted: Vec<&Run> = runs.into_iter().collect();
    sorted.sort_by(|a, b| py::order(middle(a), middle(b)).then_with(|| py::order(a.x, b.x)));
    let mut rows: Vec<(f64, Vec<&Run>)> = Vec::new();
    for run in sorted {
        let mid = middle(run);
        match rows.last_mut() {
            Some((first, cells)) if (*first - mid).abs() <= 3.0 => cells.push(run),
            _ => rows.push((mid, vec![run])),
        }
    }
    rows.into_iter()
        .map(|(_, mut cells)| {
            cells.sort_by(|a, b| py::order(a.x, b.x));
            cells
        })
        .collect()
}

/// Stretches of a line made of 3+ separated cells, at least two of them numbers.
fn data_rows(runs: &[Run]) -> Vec<Vec<&Run>> {
    let mut out = Vec::new();
    for line in rows_of(runs) {
        let mut chunk: Vec<&Run> = vec![line[0]];
        for next in line.iter().skip(1).map(|&r| Some(r)).chain([None]) {
            if let (Some(run), Some(last)) = (next, chunk.last()) {
                if run.x - (last.x + last.w) < 120.0 {
                    chunk.push(run);
                    continue;
                }
            }
            let apart = chunk
                .windows(2)
                .all(|pair| pair[1].x - (pair[0].x + pair[0].w) >= 5.0);
            if chunk.len() >= 3 && apart && chunk.iter().filter(|c| numeric(&c.text)).count() >= 2 {
                out.push(chunk.clone());
            }
            if let Some(run) = next {
                chunk = vec![run];
            }
        }
    }
    out
}

/// Data rows stacked under each other with the same outer edges belong to one table.
fn clusters(mut rows: Vec<Vec<&Run>>) -> Vec<Vec<Vec<&Run>>> {
    rows.sort_by(|a, b| py::order(a[0].y, b[0].y).then_with(|| py::order(a[0].x, b[0].x)));
    let mut tables: Vec<Vec<Vec<&Run>>> = Vec::new();
    for row in rows {
        let found = tables.iter_mut().find(|table| {
            let last = &table[table.len() - 1][0];
            (row[0].x - last.x).abs() <= 40.0
                && 0.0 < row[0].y - last.y
                && row[0].y - last.y <= last.h * 2.8
        });
        match found {
            Some(table) => table.push(row),
            None => tables.push(vec![row]),
        }
    }
    tables.retain(|table| table.len() >= 4);
    tables
}

/// The table made of these rows, or `None` when it cannot be trusted.
fn rebuild(table: &[Vec<&Run>], runs: &[Run]) -> Option<Table> {
    let mut edges: Vec<(f64, f64)> = table.iter().flatten().map(|c| (c.x, c.x + c.w)).collect();
    edges.sort_by(|a, b| py::order(a.0, b.0).then_with(|| py::order(a.1, b.1)));
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for (x1, x2) in edges {
        match spans.last_mut() {
            Some(last) if x1 <= last.1 + 2.0 => last.1 = py::max(last.1, x2),
            _ => spans.push((x1, x2)),
        }
    }
    let n = spans.len();
    let column = |run: &Run| {
        let mut hit = spans
            .iter()
            .enumerate()
            .filter(|(_, &(a, b))| py::min(b, run.x + run.w) - py::max(a, run.x) > 0.0)
            .map(|(i, _)| i);
        match (hit.next(), hit.next()) {
            (Some(i), None) => Some(i),
            _ => None,
        }
    };

    let mut grid = Vec::new();
    for row in table {
        let mut cells = vec![String::new(); n];
        for &cell in row {
            let i = column(cell)?;
            if !cells[i].is_empty() {
                return None;
            }
            cells[i] = py::strip(&cell.text).to_owned();
        }
        if cells.iter().any(String::is_empty) {
            return None;
        }
        grid.push(cells);
    }

    let (x1, x2) = (spans.first()?.0, spans.last()?.1);
    let y1 = table.first()?.first()?.y;
    let y2 = table.last()?.iter().map(|c| c.y + c.h).reduce(py::max)?;
    let inside = runs
        .iter()
        .filter(|r| y1 - 2.0 <= r.y && r.y + r.h <= y2 + 2.0 && r.x < x2 && r.x + r.w > x1)
        .count();
    if inside != table.iter().map(Vec::len).sum::<usize>() {
        return None; // other text sits inside the table
    }

    let mut header = vec![String::new(); n];
    let mut top = y1;
    let above = rows_of(runs.iter().filter(|r| {
        y1 - 60.0 <= r.y
            && r.y < y1 - 2.0
            && r.x >= x1 - 8.0
            && r.x + r.w <= x2 + 8.0
            && r.size <= 12
    }));
    for line in above.iter().rev() {
        if top - line[0].y > py::max(line[0].h * 2.8, 26.0)
            || line.iter().any(|c| column(c).is_none())
        {
            break;
        }
        for &cell in line {
            let i = column(cell)?;
            let joined = format!("{} {}", py::strip(&cell.text), header[i]);
            header[i] = py::strip(&joined).to_owned();
        }
        top = line[0].y;
    }
    if header.iter().all(String::is_empty) {
        return None; // no column headings found
    }
    let mut title: Vec<String> = Vec::new();
    let mut y = top;
    let over = rows_of(runs.iter().filter(|r| {
        top - 110.0 <= r.y && r.y < top - 2.0 && x1 - 8.0 <= r.x && r.x < x2 && r.size <= 16
    }));
    for line in over.iter().rev() {
        if y - line[0].y > 34.0 {
            break;
        }
        let words: Vec<&str> = line.iter().map(|c| py::strip(&c.text)).collect();
        title.insert(0, words.join(" "));
        y = line[0].y;
    }
    Some(Table {
        rect: [x1, top, x2, y2],
        header,
        rows: grid,
        title: title.join(" "),
    })
}

fn packed<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    words.into_iter().flat_map(py::split).collect()
}

/// Whether every row appears among the lines of `text`, cells in the same order.
fn agrees(text: &str, rows: &[Vec<String>]) -> bool {
    // the characters Python's `splitlines` ends a line at
    let breaks = [
        '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
        '\u{2029}',
    ];
    let seen: std::collections::HashSet<String> =
        text.split(breaks).map(|line| packed([line])).collect();
    rows.iter()
        .all(|row| seen.contains(&packed(row.iter().map(String::as_str))))
}

/// `pdftotext` reads the same area its own way. An error when it cannot be run or writes what is not text.
fn second_opinion(pdf: &Path, page: i64, table: &Table) -> Result<bool> {
    // truncated towards zero, as Python's `int`
    let [x1, y1, x2, y2] = table.rect.map(|v| v / K);
    let numbers = [
        page,
        page,
        x1 as i64 - 2,
        y1 as i64 - 2,
        (x2 - x1) as i64 + 4,
        (y2 - y1) as i64 + 4,
    ]
    .map(|v| v.to_string());
    let mut args = vec![OsStr::new("-layout")];
    for (flag, value) in ["-f", "-l", "-x", "-y", "-W", "-H"].iter().zip(&numbers) {
        args.push(OsStr::new(flag));
        args.push(OsStr::new(value));
    }
    args.push(pdf.as_os_str());
    args.push(OsStr::new("-"));
    let out = poppler::run("pdftotext", &args)?;
    let text = String::from_utf8(out).map_err(|_| crate::Error::Output {
        tool: "pdftotext",
        reason: "not UTF-8".into(),
    })?;
    Ok(agrees(&text, &table.rows))
}

/// The tables among one page's small type that can be trusted as rows. `pdf`: the issue.
pub(super) fn find(pdf: &Path, page: i64, runs: &[Run]) -> Result<Vec<Table>> {
    let mut found = Vec::new();
    let mut asked = 0;
    for table in clusters(data_rows(runs)) {
        let Some(table) = rebuild(&table, runs) else {
            continue;
        };
        if asked == MAX_CHECKS {
            break;
        }
        asked += 1;
        if second_opinion(pdf, page, &table)? {
            found.push(table);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(x: f64, y: f64, w: f64, text: &str) -> Run {
        Run {
            x,
            y,
            w,
            h: 12.0,
            fam: "Made".into(),
            size: 10,
            text: text.into(),
            order: 0,
            bold: false,
            glue: false,
        }
    }

    /// A title, headings and four rows.
    fn made() -> Vec<Run> {
        // wide enough to cross two columns, so it is not taken for a heading
        let mut runs = vec![run(100.0, 56.0, 150.0, "Made up prices")];
        for (i, name) in ["Item", "Old", "New"].into_iter().enumerate() {
            runs.push(run(100.0 + 100.0 * i as f64, 80.0, 30.0, name));
        }
        for row in 0..4 {
            let y = 100.0 + 20.0 * f64::from(row);
            runs.push(run(100.0, y, 60.0, "apples"));
            runs.push(run(200.0, y, 30.0, "$1.50"));
            runs.push(run(300.0, y, 30.0, "2,000%"));
        }
        runs
    }

    #[test]
    fn rows_with_headings_are_rebuilt() {
        let runs = made();
        let tables = clusters(data_rows(&runs));
        assert_eq!(tables.len(), 1);
        let table = rebuild(&tables[0], &runs).unwrap();
        assert_eq!(table.header, ["Item", "Old", "New"]);
        assert_eq!(table.rows.len(), 4);
        assert_eq!(table.rows[0], ["apples", "$1.50", "2,000%"]);
        assert_eq!(table.title, "Made up prices");
        assert_eq!(table.rect, [100.0, 80.0, 330.0, 172.0]);
    }

    #[test]
    fn a_table_that_cannot_be_trusted_is_refused() {
        // no headings
        let mut runs = made().split_off(4);
        assert!(rebuild(&clusters(data_rows(&runs))[0], &runs).is_none());
        // other text inside it
        runs = made();
        runs.push(run(140.0, 130.0, 10.0, "stray"));
        let rows: Vec<Vec<&Run>> = runs[4..16].chunks(3).map(|c| c.iter().collect()).collect();
        assert!(rebuild(&rows, &runs).is_none());
        // three rows are not a table
        assert!(clusters(data_rows(&made()[..13])).is_empty());
    }

    #[test]
    fn cells_that_touch_or_hold_no_numbers_are_not_data() {
        assert!(numeric(" -1,234.5 % ") || numeric(" -1,234.5% "));
        assert!(numeric("..."));
        assert!(!numeric("12 May"));
        let touching = [
            run(0.0, 0.0, 30.0, "1"),
            run(32.0, 0.0, 30.0, "2"),
            run(80.0, 0.0, 30.0, "3"),
        ];
        assert!(data_rows(&touching).is_empty());
    }

    #[test]
    fn the_second_reading_must_hold_every_row() {
        let rows = vec![vec!["ab".to_owned(), "1 2".to_owned()]];
        assert!(agrees("x\n  a b    12  \n\u{c}", &rows));
        assert!(!agrees("ab\n12\n", &rows));
    }
}
