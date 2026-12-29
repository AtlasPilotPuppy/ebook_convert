//! Just enough PDF reading to look at page content streams. The file is untrusted: what a stream may unpack to
//! and how far a tree may reach are bounded.

use std::borrow::Cow;
use std::collections::HashSet;

use indexmap::IndexMap;
use miniz_oxide::inflate::core::{decompress, inflate_flags, DecompressorOxide};
use miniz_oxide::inflate::TINFLStatus;

use crate::{Error, Result};

/// One stream, unpacked (a real page full of charts reached 70 MB).
pub(super) const MAX_STREAM: usize = 256 << 20;
/// All object streams together.
const MAX_DOCUMENT: usize = 512 << 20;
/// Pages of one document.
const MAX_PAGES: usize = 5000;
/// Deepest page tree.
const MAX_TREE: usize = 64;

/// An object: what comes before its stream, and the stream as stored.
pub(super) struct Object {
    pub head: Vec<u8>,
    pub raw: Option<Vec<u8>>,
}

/// Objects by number, in the order first seen.
pub(super) type Objects = IndexMap<u64, Object>;

/// A pattern over bytes, with the ASCII meaning of `\s`, `\d` and `\b`.
macro_rules! pattern {
    ($text:expr) => {{
        static PATTERN: std::sync::LazyLock<regex::bytes::Regex> = std::sync::LazyLock::new(|| {
            regex::bytes::Regex::new(concat!("(?s-u)", $text)).expect("a fixed pattern")
        });
        &*PATTERN
    }};
}
pub(super) use pattern;

/// The bytes Python's `bytes.split` splits at.
pub(super) fn is_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0b | 0x0c | b'\r' | b' ')
}

/// `bytes.split()`.
pub(super) fn words(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|&b| is_space(b)).filter(|w| !w.is_empty())
}

fn number<T: std::str::FromStr>(digits: &[u8], what: &'static str) -> Result<T> {
    std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(Error::Content(what))
}

pub(super) fn object_number(digits: &[u8]) -> Result<u64> {
    number(digits, "an object number out of range")
}

/// The objects of every reference `N 0 R` in a piece of an object.
pub(super) fn references(data: &[u8]) -> Result<Vec<u64>> {
    pattern!(r"(\d+)\s+0\s+R")
        .captures_iter(data)
        .map(|c| object_number(&c[1]))
        .collect()
}

pub(super) fn get(objects: &Objects, num: u64) -> Result<&Object> {
    objects
        .get(&num)
        .ok_or(Error::Content("a reference to an object that is not there"))
}

/// The stream of an object, unpacked if it is deflated, to at most `limit` bytes.
pub(super) fn inflate(object: &Object, limit: usize) -> Result<Cow<'_, [u8]>> {
    let raw = object
        .raw
        .as_deref()
        .ok_or(Error::Content("a stream that is not there"))?;
    if !pattern!("FlateDecode").is_match(&object.head) {
        return Ok(Cow::Borrowed(raw));
    }
    // The output buffer does not wrap, so that a match reaching back before its start is an error, as it is
    // for zlib. A decoder with a ring buffer would make up the bytes.
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
        | inflate_flags::TINFL_FLAG_COMPUTE_ADLER32
        | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let largest = limit.saturating_add(1);
    let mut out = vec![
        0;
        raw.len()
            .saturating_mul(4)
            .clamp(1 << 10, 1 << 24)
            .min(largest)
    ];
    let mut state = Box::<DecompressorOxide>::default();
    let (mut read, mut written) = (0, 0);
    loop {
        // what follows the end of the deflated data is not looked at
        let (status, took, made) = decompress(&mut state, &raw[read..], &mut out, written, flags);
        read = (read + took).min(raw.len());
        written += made;
        if written > limit || status == TINFLStatus::HasMoreOutput && out.len() == largest {
            return Err(Error::Content("a stream unpacks to too much"));
        }
        match status {
            TINFLStatus::HasMoreOutput => {
                out.resize(out.len().saturating_mul(2).min(largest), 0);
            }
            // a stream cut short gives what it has
            TINFLStatus::Done
            | TINFLStatus::NeedsMoreInput
            | TINFLStatus::FailedCannotMakeProgress => {
                out.truncate(written);
                return Ok(Cow::Owned(out));
            }
            _ => return Err(Error::Content("a stream that cannot be unpacked")),
        }
    }
}

/// Finds objects by looking for them, not through the file's own tables, which are often wrong.
pub(super) fn load(data: &[u8]) -> Result<Objects> {
    let mut objects = Objects::new();
    // objects do not overlap, so their copies never add up to more than the file
    let mut taken = 0;
    for found in pattern!(r"(\d+)\s+(\d+)\s+obj\b").captures_iter(data) {
        let whole = found.get(0).expect("group 0 is the match");
        if whole.start() < taken {
            continue; // words inside the last object or its stream
        }
        let Some(end) = pattern!("endobj").find_at(data, whole.end()) else {
            break;
        };
        let body = &data[whole.end()..end.start()];
        let object = match pattern!(r"stream\r?\n").find(body) {
            Some(keyword) => {
                let start = whole.end() + keyword.end();
                let Some(stop) = pattern!("endstream").find_at(data, start) else {
                    break;
                };
                taken = end.start().max(stop.start());
                Object {
                    head: body[..keyword.start()].to_vec(),
                    raw: Some(data[start..stop.start()].to_vec()),
                }
            }
            None => {
                taken = end.start();
                Object {
                    head: body.to_vec(),
                    raw: None,
                }
            }
        };
        // a number too large to be referred to is left out
        if let Ok(num) = object_number(&found[1]) {
            objects.insert(num, object);
        }
    }
    unpack(&mut objects, MAX_STREAM, MAX_DOCUMENT)?;
    Ok(objects)
}

/// Adds the objects stored inside object streams.
fn unpack(objects: &mut Objects, max_stream: usize, max_document: usize) -> Result<()> {
    const BROKEN: &str = "an object stream that cannot be read";
    let mut unpacked = 0;
    for index in 0..objects.len() {
        let object = &objects[index];
        if object.raw.is_none() || !pattern!(r"/Type\s*/ObjStm").is_match(&object.head) {
            continue;
        }
        let data = inflate(object, max_stream)?.into_owned();
        unpacked += data.len();
        if unpacked > max_document {
            return Err(Error::Content("object streams unpack to too much"));
        }
        let value = |found: Option<regex::bytes::Captures>| {
            number::<usize>(&found.ok_or(Error::Content(BROKEN))?[1], BROKEN)
        };
        let count = value(pattern!(r"/N\s+(\d+)").captures(&object.head))?;
        let first = value(pattern!(r"/First\s+(\d+)").captures(&object.head))?;
        let numbers = words(&data[..first.min(data.len())])
            .map(|w| number::<i64>(w, BROKEN))
            .collect::<Result<Vec<i64>>>()?;
        if count > numbers.len() / 2 {
            return Err(Error::Content(
                "an object stream claims more objects than it lists",
            ));
        }
        // else one stretch of bytes could be copied for every object
        let overlap = Error::Content("an object stream's offsets overlap or leave it");
        let at = |i: usize| {
            i64::try_from(first)
                .ok()
                .and_then(|f| f.checked_add(numbers[i]))
                .and_then(|a| usize::try_from(a).ok())
        };
        for i in 0..count {
            let start = at(2 * i + 1);
            let stop = if i + 1 < count {
                at(2 * i + 3)
            } else {
                Some(data.len())
            };
            let (Some(a), Some(b)) = (start, stop) else {
                return Err(overlap);
            };
            if !(first <= a && a <= b && b <= data.len()) {
                return Err(overlap);
            }
            if let Ok(num) = u64::try_from(numbers[2 * i]) {
                objects.entry(num).or_insert_with(|| Object {
                    head: data[a..b].to_vec(),
                    raw: None,
                });
            }
        }
    }
    Ok(())
}

/// The object numbers of the pages, in order.
pub(super) fn pages(objects: &Objects) -> Result<Vec<u64>> {
    let root = objects
        .values()
        .find(|o| pattern!(r"/Type\s*/Catalog").is_match(&o.head))
        .ok_or(Error::Content("no catalog"))?;
    let tree = pattern!(r"/Pages\s+(\d+)\s+0\s+R")
        .captures(&root.head)
        .ok_or(Error::Content("no page tree"))?;
    let mut out = Vec::new();
    walk(
        objects,
        object_number(&tree[1])?,
        0,
        &mut HashSet::new(),
        &mut out,
    )?;
    Ok(out)
}

fn walk(
    objects: &Objects,
    num: u64,
    depth: usize,
    seen: &mut HashSet<u64>,
    out: &mut Vec<u64>,
) -> Result<()> {
    if seen.contains(&num) || depth > MAX_TREE || out.len() >= MAX_PAGES {
        return Err(Error::Content("the page tree loops or is too large"));
    }
    seen.insert(num);
    let head = &get(objects, num)?.head;
    match pattern!(r"/Kids\s*\[([^\]]*)\]").captures(head) {
        Some(kids) => {
            for kid in references(&kids[1])? {
                walk(objects, kid, depth + 1, seen, out)?;
            }
        }
        None => out.push(num),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    pub(in super::super) fn document(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        for (n, body) in objects.iter().enumerate() {
            out.extend(format!("{} 0 obj\n", n + 1).into_bytes());
            out.extend(body);
            out.extend(b"\nendobj\n");
        }
        out.extend(b"%%EOF");
        out
    }

    fn streamed(head: &str, data: &[u8]) -> Vec<u8> {
        let mut out = format!("<< {head} /Length {} >>\nstream\n", data.len()).into_bytes();
        out.extend(data);
        out.extend(b"\nendstream");
        out
    }

    fn deflate(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn flate(raw: Vec<u8>) -> Object {
        Object {
            head: b"/Filter /FlateDecode".to_vec(),
            raw: Some(raw),
        }
    }

    #[test]
    fn a_stream_that_unpacks_without_end_is_refused() {
        let bomb = flate(deflate(&[b' '; 100_000]));
        assert!(inflate(&bomb, 1000).is_err());
        assert_eq!(inflate(&bomb, 100_000).unwrap().len(), 100_000);
        assert!(inflate(&bomb, 99_999).is_err());
    }

    #[test]
    fn a_stream_is_unpacked_as_far_as_it_goes() {
        let mut raw = deflate(b"made up words made up words");
        raw.extend(b"\r\n");
        assert_eq!(
            &*inflate(&flate(raw.clone()), 100).unwrap(),
            b"made up words made up words"
        );
        raw.truncate(8);
        let object = flate(raw);
        let part = inflate(&object, 100).unwrap();
        assert!(b"made up words".starts_with(&part));
        assert!(inflate(&flate(b"nonsense".to_vec()), 100).is_err());
        // a fixed-code block whose first thing is a copy from one byte back, where there is nothing yet
        let reaches_back = flate(vec![0x78, 0x9c, 0x03, 0x02, 0x00]);
        assert!(inflate(&reaches_back, 100).is_err());
    }

    #[test]
    fn a_page_tree_that_loops_is_refused() {
        let file = document(&[
            b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
            b"<< /Type /Pages /Kids [2 0 R 2 0 R] >>".to_vec(),
        ]);
        assert!(pages(&load(&file).unwrap()).is_err());
    }

    #[test]
    fn object_offsets_that_overlap_are_refused() {
        let mut inner = b"7 9 8 0 ".to_vec(); // the second object starts before the first
        inner.extend([b'x'; 100]);
        let file = document(&[streamed("/Type /ObjStm /N 2 /First 8", &inner)]);
        assert!(load(&file).is_err());
        let file = document(&[streamed("/Type /ObjStm /N 9 /First 8", &inner)]);
        assert!(load(&file).is_err());
    }

    #[test]
    fn an_object_stream_adds_what_is_not_there_yet() {
        let file = document(&[
            b"<< /Old >>".to_vec(),
            streamed(
                "/Type /ObjStm /N 2 /First 8 /Filter /FlateDecode",
                &deflate(b"1 0 9 3 aaabbb"),
            ),
        ]);
        let objects = load(&file).unwrap();
        assert_eq!(objects[&1].head, b"\n<< /Old >>\n");
        assert_eq!(objects[&9].head, b"bbb");
        assert_eq!(objects.keys().collect::<Vec<_>>(), [&1, &2, &9]);
    }

    #[test]
    fn object_headers_inside_an_object_are_not_copied_again() {
        let mut nested: String = (100..2100).map(|n| format!(" {n} 0 obj")).collect();
        nested.push_str(" << >>");
        let objects = load(&document(&[nested.into_bytes()])).unwrap();
        assert_eq!(objects.keys().collect::<Vec<_>>(), [&1]);
    }
}
