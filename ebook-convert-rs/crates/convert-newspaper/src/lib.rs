//! Born-digital newspaper PDFs, multi-column and untagged, read back into pages and articles.
//!
//! This is a port of the Python parser in `newspaper/newsparse`, which is the reference: every stage must give
//! the same result (see `newspaper/PARITY.md`). Built so far: publication profiles, extraction with poppler's
//! `pdfinfo`, `pdftohtml`, `pdftotext` and `pdftocairo`, printed lines, the grouping of body lines into stories,
//! each page read into typed blocks and articles ([`page`]), what spans pages (page labels, section names, joining
//! the parts of a story: [`issue`]), the parse as JSON ([`output`]), the book ([`book`]) and the input plugin that
//! makes it for a conversion ([`plugin`]).
//!
//! A PDF is untrusted input. What it can make this crate read, unpack or wait for is bounded.

pub mod book;
pub mod briefs;
pub mod dump;
mod error;
pub mod extract;
pub mod faces;
pub mod geom;
pub mod group;
pub mod issue;
pub mod jumps;
pub mod layout;
pub mod lines;
pub mod media;
pub mod notices;
pub mod output;
pub mod page;
pub mod pattern;
pub mod plugin;
pub mod profile;
mod py;
pub mod stitch;

pub use error::{Error, Result};

/// The page numbers of `--pages`, such as `1,3,5-7`, in the order written.
pub fn parse_page_list(value: &str) -> Result<Vec<i64>> {
    /// More numbers than any document has pages: a longer list is a typing error.
    const MAX_NUMBERS: usize = 100_000;
    let bad = || Error::PageList(value.to_owned());
    let number = |text: &str| py::strip(text).parse::<i64>().map_err(|_| bad());
    let mut out = Vec::new();
    for part in value.split(',') {
        let (first, last) = part.split_once('-').unwrap_or((part, ""));
        let first = number(first)?;
        let last = if last.is_empty() {
            first
        } else {
            number(last)?
        };
        for page in first..=last {
            if out.len() == MAX_NUMBERS {
                return Err(bad());
            }
            out.push(page);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_lists_take_numbers_and_ranges() {
        assert_eq!(parse_page_list("1,3,5-7").unwrap(), vec![1i64, 3, 5, 6, 7]);
        assert_eq!(parse_page_list("5-3").unwrap(), Vec::<i64>::new());
        assert!(parse_page_list("1,a").is_err());
        assert!(parse_page_list("-3").is_err());
        assert!(parse_page_list("1-999999999999").is_err());
    }
}
