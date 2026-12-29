//! Where each piece of text is drawn, and inside which text object (`BT`..`ET`) and reusable form. Reads the
//! PDF's drawing instructions directly; positions only, no font decoding.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use super::pdfobj::{self, pattern, Object, Objects};
use crate::{Error, Result};

/// Where one string is shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Show {
    /// PDF user space, from the left.
    pub x: f64,
    /// PDF user space, from the bottom.
    pub y: f64,
    /// The text object, counted from 1 over the page; 0 outside any.
    pub text_object: u32,
    /// The object number of the form drawing it, 0 for the page.
    pub form: u64,
}

/// What one page may make the reader do: forms can draw forms many times over.
#[derive(Debug, Clone, Copy)]
struct Limits {
    forms: usize,
    bytes: usize,
    shows: usize,
    /// Operands waiting for an operator (the last six are used).
    args: usize,
    /// Nested `q`.
    saved: usize,
}

const LIMITS: Limits = Limits {
    forms: 20_000,
    bytes: 512 << 20,
    shows: 500_000,
    args: 4096,
    saved: 1024,
};
/// Forms inside forms.
const MAX_NESTED: usize = 6;

type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// Apply `a`, then `b` (PDF row-vector convention).
fn mul(a: Matrix, b: Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

/// `\d+(\.\d*)?|\.\d+` and nothing else.
fn is_unsigned(token: &[u8]) -> bool {
    let mut digits = 0;
    let mut points = 0;
    for &b in token {
        match b {
            b'0'..=b'9' => digits += 1,
            b'.' => points += 1,
            _ => return false,
        }
    }
    digits > 0 && points <= 1
}

fn signed_number(token: &[u8]) -> Option<f64> {
    let body = match token.first() {
        Some(b'+' | b'-') => &token[1..],
        _ => token,
    };
    if !is_unsigned(body) {
        return None;
    }
    std::str::from_utf8(token).ok()?.parse().ok()
}

/// The next run of bytes without white space at or after `from`.
fn token_at(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let start = from + data[from..].iter().position(|&b| !pdfobj::is_space(b))?;
    let end = data[start..]
        .iter()
        .position(|&b| pdfobj::is_space(b))
        .map_or(data.len(), |n| start + n);
    Some((start, end))
}

/// Cuts runs of path drawing ("12 30 l"): they place no text and can be most of a page. A run is two to six
/// numbers and one of `m l c v y re`, each between white space. Looks at each token a few times at most.
fn drop_paths(data: &[u8]) -> Cow<'_, [u8]> {
    let mut out = Vec::new();
    let (mut copied, mut at) = (0, 0);
    while let Some((start, end)) = token_at(data, at) {
        at = end;
        let mut token = (start, end);
        let mut numbers = 0;
        let operator = loop {
            let text = &data[token.0..token.1];
            if !is_path_number(text) {
                break Some(token);
            }
            numbers += 1;
            match token_at(data, token.1) {
                Some(next) if numbers <= 6 => token = next,
                _ => break None,
            }
        };
        let Some((from, to)) = operator else { continue };
        if (2..=6).contains(&numbers)
            && matches!(&data[from..to], b"m" | b"l" | b"c" | b"v" | b"y" | b"re")
        {
            let mut after = to;
            while data.get(after).is_some_and(|&b| pdfobj::is_space(b)) {
                after += 1;
            }
            out.extend_from_slice(&data[copied..start]);
            (copied, at) = (after, after);
        }
    }
    if copied == 0 && out.is_empty() {
        return Cow::Borrowed(data);
    }
    out.extend_from_slice(&data[copied..]);
    Cow::Owned(out)
}

/// `-?(\d+(\.\d*)?|\.\d+)`.
fn is_path_number(token: &[u8]) -> bool {
    is_unsigned(token.strip_prefix(b"-").unwrap_or(token))
}

enum Arg<'a> {
    Number(f64),
    Name(&'a [u8]),
}

/// The last `N` numbers among the operands, in order, or `None` if there are fewer.
fn last<const N: usize>(args: &[Arg]) -> Option<[f64; N]> {
    let mut out = [0.0; N];
    let mut found = args.iter().rev().filter_map(|a| match a {
        Arg::Number(v) => Some(*v),
        Arg::Name(_) => None,
    });
    for slot in out.iter_mut().rev() {
        *slot = found.next()?;
    }
    Some(out)
}

type XObjects = HashMap<Vec<u8>, u64>;

/// What has been spent on one page, and what was found.
#[derive(Default)]
struct PageRead {
    out: Vec<Show>,
    text_objects: u32,
    forms: usize,
    bytes: usize,
}

/// The content streams of one PDF.
pub struct Doc {
    objects: Objects,
    pages: Vec<u64>,
    limits: Limits,
}

impl Doc {
    /// Reads the file and finds its pages.
    pub fn open(path: &Path) -> Result<Self> {
        let data = std::fs::read(path).map_err(|e| Error::io("read", path, e))?;
        Self::parse(&data)
    }

    fn parse(data: &[u8]) -> Result<Self> {
        let objects = pdfobj::load(data)?;
        let pages = pdfobj::pages(&objects)?;
        Ok(Doc {
            objects,
            pages,
            limits: LIMITS,
        })
    }

    /// Where strings are shown on a page, in drawing order. Pages count from 1.
    pub fn shows(&self, page: usize) -> Result<Vec<Show>> {
        let num = *page
            .checked_sub(1)
            .and_then(|i| self.pages.get(i))
            .ok_or(Error::Content("no such page"))?;
        let head = &pdfobj::get(&self.objects, num)?.head;
        let mut read = PageRead::default();
        let content = self.content(head)?;
        let xobjects = self.xobjects(head)?;
        self.run(&content, &xobjects, IDENTITY, 0, &mut read, &mut Vec::new())?;
        Ok(read.out)
    }

    /// A page's content streams joined.
    fn content(&self, head: &[u8]) -> Result<Vec<u8>> {
        let contents = pattern!(r"/Contents\s*(\[[^\]]*\]|\d+\s+0\s+R)")
            .captures(head)
            .ok_or(Error::Content("a page without contents"))?;
        let mut references = pdfobj::references(&contents[1])?;
        if let [only] = references[..] {
            let object = pdfobj::get(&self.objects, only)?;
            if object.raw.is_none() {
                references = pdfobj::references(&object.head)?;
            }
        }
        let mut out = Vec::new();
        let mut size = 0;
        for (i, num) in references.into_iter().enumerate() {
            let object = pdfobj::get(&self.objects, num)?;
            let part = pdfobj::inflate(object, pdfobj::MAX_STREAM)?;
            size += part.len();
            if size > pdfobj::MAX_STREAM {
                return Err(Error::Content("a page's content is too large"));
            }
            if i > 0 {
                out.push(b'\n');
            }
            out.extend_from_slice(&part);
        }
        Ok(out)
    }

    /// Names to object numbers of what a page or form can draw, from its own dictionary.
    fn xobjects(&self, head: &[u8]) -> Result<XObjects> {
        let resources = match pattern!(r"/Resources\s+(\d+)\s+0\s+R").captures(head) {
            Some(found) => &pdfobj::get(&self.objects, pdfobj::object_number(&found[1])?)?.head,
            None => head,
        };
        let found = pattern!(r"/XObject\s+(\d+)\s+0\s+R")
            .captures(resources)
            .or_else(|| pattern!(r"/XObject\s*<<(.*?)>>").captures(resources));
        let Some(found) = found else {
            return Ok(XObjects::new());
        };
        let mut body = found.get(1).map_or(&b""[..], |m| m.as_bytes());
        let mut bare = body;
        while let [first, rest @ ..] = bare {
            if !pdfobj::is_space(*first) {
                break;
            }
            bare = rest;
        }
        while let [rest @ .., end] = bare {
            if !pdfobj::is_space(*end) {
                break;
            }
            bare = rest;
        }
        if !bare.is_empty() && bare.iter().all(u8::is_ascii_digit) {
            body = &pdfobj::get(&self.objects, pdfobj::object_number(bare)?)?.head;
        }
        pattern!(r"/([^\s/<>\[\]]+)\s+(\d+)\s+0\s+R")
            .captures_iter(body)
            .map(|c| Ok((c[1].to_vec(), pdfobj::object_number(&c[2])?)))
            .collect()
    }

    /// The form a `Do` draws, if it is one and is not already being drawn.
    fn form(
        &self,
        name: &[u8],
        xobjects: &XObjects,
        active: &[u64],
    ) -> Result<Option<(u64, &Object)>> {
        let Some(&num) = xobjects.get(name) else {
            return Ok(None);
        };
        if active.contains(&num) {
            return Ok(None); // a form that draws itself is not followed
        }
        let object = pdfobj::get(&self.objects, num)?;
        let is_form = object.raw.is_some() && pattern!(r"/Subtype\s*/Form").is_match(&object.head);
        Ok(is_form.then_some((num, object)))
    }

    fn run(
        &self,
        data: &[u8],
        xobjects: &XObjects,
        mut ctm: Matrix,
        form: u64,
        read: &mut PageRead,
        active: &mut Vec<u64>,
    ) -> Result<()> {
        read.bytes = read.bytes.saturating_add(data.len());
        if read.bytes > self.limits.bytes {
            return Err(Error::Content("a page draws too much"));
        }
        let data = drop_paths(data);
        let mut saved: Vec<Matrix> = Vec::new();
        let mut args: Vec<Arg> = Vec::new();
        let (mut tm, mut lm) = (IDENTITY, IDENTITY);
        let (mut leading, mut text_object) = (0.0, 0);
        // a string, a dictionary, a hex string, brackets, a name, a comment or a word
        let tokens = pattern!(
            r"\((?:\\.|[^\\()]|\((?:\\.|[^\\()])*\))*\)|<<|>>|<[0-9A-Fa-f\s]*>|\[|\]|/[^\s/<>\[\]()]*|%[^\r\n]*|[^\s/<>\[\]()%]+"
        );
        for found in tokens.find_iter(&data) {
            let t = found.as_bytes();
            if args.len() > self.limits.args {
                args.drain(..args.len() - 16);
            }
            if let Some(number) = signed_number(t) {
                args.push(Arg::Number(number));
                continue;
            }
            if matches!(t[0], b'(' | b'<' | b'/' | b'[' | b']' | b'%') || t == b">>" {
                if t[0] == b'/' {
                    args.push(Arg::Name(&t[1..]));
                }
                continue;
            }
            match t {
                b"q" if saved.len() < self.limits.saved => saved.push(ctm),
                b"Q" => ctm = saved.pop().unwrap_or(ctm),
                b"cm" => {
                    if let Some(m) = last::<6>(&args) {
                        ctm = mul(m, ctm);
                    }
                }
                b"BT" => {
                    (tm, lm) = (IDENTITY, IDENTITY);
                    read.text_objects += 1;
                    text_object = read.text_objects;
                }
                b"TL" => {
                    if let Some([value]) = last(&args) {
                        leading = value;
                    }
                }
                b"Td" | b"TD" => {
                    if let Some([x, y]) = last(&args) {
                        if t == b"TD" {
                            leading = -y;
                        }
                        lm = mul([1.0, 0.0, 0.0, 1.0, x, y], lm);
                        tm = lm;
                    }
                }
                b"Tm" => {
                    if let Some(m) = last::<6>(&args) {
                        (tm, lm) = (m, m);
                    }
                }
                b"T*" => {
                    lm = mul([1.0, 0.0, 0.0, 1.0, 0.0, -leading], lm);
                    tm = lm;
                }
                b"Tj" | b"TJ" | b"'" | b"\"" => {
                    if matches!(t, b"'" | b"\"") {
                        lm = mul([1.0, 0.0, 0.0, 1.0, 0.0, -leading], lm);
                        tm = lm;
                    }
                    let m = mul(tm, ctm);
                    if read.out.len() >= self.limits.shows {
                        return Err(Error::Content("a page draws too much text"));
                    }
                    read.out.push(Show {
                        x: m[4],
                        y: m[5],
                        text_object,
                        form,
                    });
                }
                b"Do" if active.len() < MAX_NESTED => {
                    if let Some(Arg::Name(name)) = args.last() {
                        if let Some((num, object)) = self.form(name, xobjects, active)? {
                            self.draw(num, object, xobjects, ctm, read, active)?;
                        }
                    }
                }
                _ => {}
            }
            args.clear();
        }
        Ok(())
    }

    fn draw(
        &self,
        num: u64,
        object: &Object,
        outer: &XObjects,
        ctm: Matrix,
        read: &mut PageRead,
        active: &mut Vec<u64>,
    ) -> Result<()> {
        let matrix = match pattern!(r"/Matrix\s*\[([^\]]*)\]").captures(&object.head) {
            None => IDENTITY,
            Some(found) => {
                let values = pdfobj::words(&found[1])
                    .map(|w| crate::py::float(std::str::from_utf8(w).ok()?))
                    .collect::<Option<Vec<f64>>>();
                values
                    .as_deref()
                    .and_then(|v| Matrix::try_from(v.get(..6)?).ok())
                    .ok_or(Error::Content("a form with a broken matrix"))?
            }
        };
        read.forms += 1;
        if read.forms > self.limits.forms {
            return Err(Error::Content("a page draws too many forms"));
        }
        let data = pdfobj::inflate(object, pdfobj::MAX_STREAM)?;
        let own = self.xobjects(&object.head)?;
        let xobjects = if own.is_empty() { outer } else { &own };
        active.push(num);
        let done = self.run(&data, xobjects, mul(matrix, ctm), num, read, active);
        active.pop();
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf(objects: &[&str]) -> Vec<u8> {
        let mut out = b"%PDF-1.4\n".to_vec();
        for (n, body) in objects.iter().enumerate() {
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", n + 1).into_bytes());
        }
        out
    }

    fn streamed(head: &str, data: &str) -> String {
        format!(
            "<< {head} /Length {} >>\nstream\n{data}\nendstream",
            data.len()
        )
    }

    fn one_page(page: &str, rest: &[String]) -> Doc {
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
            page,
        ];
        objects.extend(rest.iter().map(String::as_str));
        Doc::parse(&pdf(&objects)).unwrap()
    }

    fn show(x: f64, y: f64, text_object: u32, form: u64) -> Show {
        Show {
            x,
            y,
            text_object,
            form,
        }
    }

    #[test]
    fn text_is_placed_by_the_operators() {
        let ops =
            "(x) Tj q 2 0 0 2 0 0 cm BT 10 20 Td (a \\) (b) c) Tj 0 -5 TD [(a) 3 (b)] TJ T* (y) ' \
                   1 0 0 1 3 4 Tm <41> Tj ET Q 5 5 m 6 6 l S BT 7 TL 1 2 (z) \" ET";
        let doc = one_page("<< /Type /Page /Contents 4 0 R >>", &[streamed("", ops)]);
        assert_eq!(
            doc.shows(1).unwrap(),
            [
                show(0.0, 0.0, 0, 0),
                show(20.0, 40.0, 1, 0),
                show(20.0, 30.0, 1, 0),
                show(20.0, 10.0, 1, 0),
                show(6.0, 8.0, 1, 0),
                show(0.0, -7.0, 2, 0),
            ]
        );
        assert!(doc.shows(2).is_err());
        assert!(doc.shows(0).is_err());
    }

    #[test]
    fn a_form_that_draws_itself_is_read_once() {
        let inner = format!("BT 10 20 Td (x) Tj ET {}", "/F Do ".repeat(50));
        let doc = one_page(
            "<< /Type /Page /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>",
            &[
                streamed("", "/F Do"),
                streamed(
                    "/Type /XObject /Subtype /Form /Resources << /XObject << /F 5 0 R >> >>",
                    &inner,
                ),
            ],
        );
        assert_eq!(doc.shows(1).unwrap(), [show(10.0, 20.0, 1, 5)]);
    }

    #[test]
    fn what_one_page_may_draw_is_bounded() {
        let mut doc = one_page(
            "<< /Type /Page /Resources << /XObject << /F 5 0 R >> >> /Contents 4 0 R >>",
            &[
                streamed("", &"/F Do ".repeat(20)),
                streamed("/Subtype /Form", &"BT (x) Tj ET ".repeat(5)),
            ],
        );
        assert_eq!(doc.shows(1).unwrap().len(), 100);
        for limits in [
            Limits {
                shows: 10,
                ..LIMITS
            },
            Limits {
                forms: 10,
                ..LIMITS
            },
            Limits {
                bytes: 200,
                ..LIMITS
            },
        ] {
            doc.limits = limits;
            assert!(doc.shows(1).is_err());
        }
        // operands without end and saves without end are dropped, not kept
        let ops = format!(
            "{}{} BT 1 2 Td (x) Tj",
            "q ".repeat(3000),
            "7 ".repeat(9000)
        );
        let doc = one_page("<< /Type /Page /Contents 4 0 R >>", &[streamed("", &ops)]);
        assert_eq!(doc.shows(1).unwrap(), [show(1.0, 2.0, 1, 0)]);
    }

    #[test]
    fn path_drawing_is_cut() {
        let cut = |s: &str| String::from_utf8(drop_paths(s.as_bytes()).into_owned()).unwrap();
        assert_eq!(cut("q 1 2 m 3. .4 l 1 2 3 4 re f Q"), "q f Q");
        assert_eq!(cut("1 2 3 4 5 6 7 l x"), "1 x");
        assert_eq!(cut("1 2 3 4 5 6 7 8 c"), "1 2 ");
        assert_eq!(cut("5 l +1 2 m 1 2 mm a1 2 m"), "5 l +1 2 m 1 2 mm a1 2 m");
        assert_eq!(cut("-1 -2 v\n"), "");
    }

    #[test]
    fn long_digit_strings_take_no_time() {
        let started = std::time::Instant::now();
        let mut long = "1".repeat(100_000);
        assert_eq!(signed_number(format!("{long}x").as_bytes()), None);
        long.push_str(" 2 3 ");
        drop_paths(long.repeat(20).as_bytes());
        assert!(started.elapsed().as_secs() < 5);
    }
}
