//! Running the poppler tools and reading what they write. Every run has a time limit, what is read back has a
//! size limit, and the tools' warnings, which can quote the document, are discarded.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use quick_xml::events::Event;
use regex::Regex;

use super::words::{translate_ligatures, Word};
use super::{Rect, Run, K};
use crate::{py, Error, Result};

/// Longest a tool may run.
const TIMEOUT: Duration = Duration::from_secs(900);
/// Most a tool may write, to its output or to one file.
pub(crate) const MAX_OUTPUT: u64 = 1 << 30;

/// A child that is killed unless it has been waited for.
struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        // both fail harmlessly once the child has been reaped
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Runs a program and returns what it printed. Fails on a non-zero exit, after `timeout`, or past `limit` bytes.
pub(crate) fn run_tool<S: AsRef<OsStr>>(
    program: &str,
    args: &[S],
    timeout: Duration,
    limit: u64,
) -> Result<Vec<u8>> {
    run_keeping(program, args, timeout, limit, |chunk, out| {
        out.extend_from_slice(chunk)
    })
}

/// [`run_tool`], with `keep` choosing what of each piece of output is stored. `limit` bounds what the tool
/// writes, not what is kept of it.
fn run_keeping<S: AsRef<OsStr>>(
    program: &str,
    args: &[S],
    timeout: Duration,
    limit: u64,
    mut keep: impl FnMut(&[u8], &mut Vec<u8>) + Send + 'static,
) -> Result<Vec<u8>> {
    let failed = |reason: String| Error::Tool {
        tool: program.to_owned(),
        reason,
    };
    let deadline = Instant::now() + timeout;
    let late = || failed(format!("no result after {} s", timeout.as_secs()));
    let mut child = Guard(
        Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| failed(format!("cannot run: {e}")))?,
    );
    let pipe = child
        .0
        .stdout
        .take()
        .ok_or_else(|| failed("no output".into()))?;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut pipe = pipe.take(limit.saturating_add(1));
        let mut chunk = vec![0; 1 << 16];
        let (mut out, mut read) = (Vec::new(), 0u64);
        let done = loop {
            match pipe.read(&mut chunk) {
                Ok(0) => break Ok((out, read)),
                Ok(n) => {
                    read += n as u64;
                    keep(&chunk[..n], &mut out);
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        let _ = send.send(done);
    });
    let (out, read) = receive
        .recv_timeout(timeout)
        .map_err(|_| late())?
        .map_err(|e| failed(format!("cannot read its output: {e}")))?;
    if read > limit {
        return Err(failed("wrote too much".into()));
    }
    let mut pause = Duration::from_micros(100);
    loop {
        match child
            .0
            .try_wait()
            .map_err(|e| failed(format!("cannot wait: {e}")))?
        {
            Some(status) if status.success() => return Ok(out),
            Some(status) => return Err(failed(format!("{status}"))),
            None if Instant::now() >= deadline => return Err(late()),
            None => std::thread::sleep(pause),
        }
        pause = (pause * 2).min(Duration::from_millis(10));
    }
}

/// [`run_tool`] with the usual limits.
pub(crate) fn run(program: &str, args: &[&OsStr]) -> Result<Vec<u8>> {
    run_tool(program, args, TIMEOUT, MAX_OUTPUT)
}

/// A folder only its owner can enter, removed when dropped.
pub(crate) fn private_folder() -> Result<tempfile::TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("newspaper-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir()
        .map_err(|e| Error::io("create a folder in", &std::env::temp_dir(), e))
}

/// A tool's file as Python reads it in text mode: invalid UTF-8 replaced, every line end a newline.
fn read_text(path: &Path, tool: &'static str) -> Result<String> {
    let mut raw = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_OUTPUT + 1).read_to_end(&mut raw))
        .map_err(|e| Error::io("read", path, e))?;
    if raw.len() as u64 > MAX_OUTPUT {
        return Err(Error::Output {
            tool,
            reason: "too large".into(),
        });
    }
    let text = match String::from_utf8(raw) {
        Ok(text) => text,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    if text.contains('\r') {
        Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        Ok(text)
    }
}

/// Text of an XML file from a PDF: no DTD (so no entity expansion), no control characters.
fn clean_xml(raw: &str) -> String {
    static DOCTYPE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"<!DOCTYPE[^>]*>").expect("a fixed pattern"));
    DOCTYPE
        .replace_all(raw, "")
        .chars()
        .filter(|&c| {
            !matches!(c, '\0'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
        })
        .collect()
}

/// What `pdfinfo -box` prints, as page to (media box, crop box).
fn parse_boxes(out: &str) -> Result<BTreeMap<i64, (Rect, Rect)>> {
    static LINE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?m)^Page\s+(\d+)\s+(MediaBox|CropBox):\s+([-\d. ]+)$")
            .expect("a fixed pattern")
    });
    let bad = || Error::Output {
        tool: "pdfinfo",
        reason: "a page box that is not four numbers".into(),
    };
    let mut found: BTreeMap<i64, [Option<Rect>; 2]> = BTreeMap::new();
    for line in LINE.captures_iter(out) {
        let page: i64 = line[1].parse().map_err(|_| bad())?;
        let values = py::split(&line[3])
            .map(py::float)
            .collect::<Option<Vec<f64>>>()
            .ok_or_else(bad)?;
        let rect: Rect = values
            .get(..4)
            .ok_or_else(bad)?
            .try_into()
            .map_err(|_| bad())?;
        found.entry(page).or_default()[usize::from(&line[2] == "CropBox")] = Some(rect);
    }
    found
        .into_iter()
        .map(|(page, [media, crop])| Ok((page, (media.ok_or_else(bad)?, crop.ok_or_else(bad)?))))
        .collect()
}

/// The media and crop box of every page, in PDF user space.
pub(super) fn page_boxes(pdf: &Path) -> Result<BTreeMap<i64, (Rect, Rect)>> {
    static PAGES: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^Pages:\s+(\d+)").expect("a fixed pattern"));
    let head = run("pdfinfo", &[pdf.as_os_str()])?;
    let head = String::from_utf8_lossy(&head);
    let pages = PAGES.captures(&head).ok_or(Error::NotPdf)?;
    let out = run(
        "pdfinfo",
        &[
            OsStr::new("-f"),
            OsStr::new("1"),
            OsStr::new("-l"),
            OsStr::new(&pages[1]),
            OsStr::new("-box"),
            pdf.as_os_str(),
        ],
    )?;
    parse_boxes(&String::from_utf8_lossy(&out))
}

/// A page as `pdftohtml` describes it.
pub(super) struct TextPage {
    pub width: f64,
    pub height: f64,
    pub runs: Vec<Run>,
}

/// An attribute without a namespace.
pub(super) fn attribute<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.namespace().is_none() && a.name() == name)
        .map(|a| a.value())
}

/// The children of an element that have this name.
fn children<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &'static str,
) -> impl Iterator<Item = roxmltree::Node<'a, 'input>> {
    node.children()
        .filter(move |c| c.is_element() && c.tag_name().name() == name)
}

/// Reads `pdftohtml -xml` output.
fn parse_text_xml(xml: &str) -> Result<HashMap<i64, TextPage>> {
    static BOLD: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)bold|black|heavy").expect("a fixed pattern"));
    let bad = |reason: String| Error::Output {
        tool: "pdftohtml",
        reason,
    };
    let document =
        roxmltree::Document::parse(xml).map_err(|e| bad(format!("not XML at {}", e.pos())))?;
    let number = |node: roxmltree::Node, name: &str| {
        attribute(node, name)
            .and_then(py::float)
            .ok_or_else(|| bad(format!("no number {name:?}")))
    };
    // a font can be declared on one page and used on a later one
    let mut fonts: HashMap<Option<&str>, (&str, i64)> = HashMap::new();
    let mut out = HashMap::new();
    for page in children(document.root_element(), "page") {
        for font in children(page, "fontspec") {
            let family = attribute(font, "family").unwrap_or("");
            let family = family.rsplit('+').next().unwrap_or(family);
            let size = number(font, "size")?;
            if !size.is_finite() {
                return Err(bad("a font size that is not a number".into()));
            }
            fonts.insert(attribute(font, "id"), (family, size as i64));
        }
        let (width, height) = (number(page, "width")?, number(page, "height")?);
        let mut runs = Vec::new();
        for (order, element) in children(page, "text").enumerate() {
            let (family, size) = fonts
                .get(&attribute(element, "font"))
                .copied()
                .unwrap_or(("", 0));
            let text: String = element
                .descendants()
                .filter(roxmltree::Node::is_text)
                .filter_map(|n| n.text())
                .collect();
            let text = translate_ligatures(&text.replace('\u{a0}', " "));
            if py::strip(&text).is_empty() {
                continue;
            }
            let bold_markup = element
                .descendants()
                .skip(1)
                .any(|n| n.is_element() && n.tag_name().name() == "b");
            runs.push(Run {
                x: number(element, "left")?,
                y: number(element, "top")?,
                w: number(element, "width")?,
                h: number(element, "height")?,
                fam: family.to_owned(),
                size,
                text,
                order,
                bold: bold_markup || BOLD.is_match(family),
                glue: false,
            });
        }
        let num = attribute(page, "number")
            .and_then(|n| py::strip(n).parse().ok())
            .ok_or_else(|| bad("a page without a number".into()))?;
        out.insert(
            num,
            TextPage {
                width,
                height,
                runs,
            },
        );
    }
    Ok(out)
}

/// The text of pages `first` to `last`, from `pdftohtml`. `stem`: a path for its output, without `.xml`.
pub(super) fn text_runs(
    pdf: &Path,
    first: i64,
    last: i64,
    stem: &Path,
) -> Result<HashMap<i64, TextPage>> {
    let (first, last) = (first.to_string(), last.to_string());
    run(
        "pdftohtml",
        &[
            OsStr::new("-q"),
            OsStr::new("-xml"),
            OsStr::new("-i"),
            OsStr::new("-nodrm"),
            OsStr::new("-f"),
            OsStr::new(&first),
            OsStr::new("-l"),
            OsStr::new(&last),
            pdf.as_os_str(),
            stem.as_os_str(),
        ],
    )?;
    let mut name = stem.as_os_str().to_owned();
    name.push(".xml");
    parse_text_xml(&clean_xml(&read_text(Path::new(&name), "pdftohtml")?))
}

/// Reads `pdftotext -bbox` output, whose pages are numbered from `first` by their place in it. The reader is
/// lenient, as metadata of the PDF can end up in the file's head.
fn parse_words_xml(xml: &str, first: i64) -> HashMap<i64, Vec<Word>> {
    let mut reader = quick_xml::Reader::from_str(xml);
    let config = reader.config_mut();
    config.check_end_names = false;
    config.allow_unmatched_ends = true;
    config.allow_dangling_amp = true;

    let mut out: HashMap<i64, Vec<Word>> = HashMap::new();
    let mut num = first - 1;
    // the word being read: its box, and its text so far
    let mut word: Option<(Rect, String)> = None;
    let finish = |word: &mut Option<(Rect, String)>, out: &mut HashMap<i64, Vec<Word>>, num| {
        if let (Some((r, text)), Some(page)) = (word.take(), out.get_mut(&num)) {
            if !text.is_empty() {
                page.push(Word {
                    x1: r[0] * K,
                    y1: r[1] * K,
                    x2: r[2] * K,
                    y2: r[3] * K,
                    text: translate_ligatures(&text),
                });
            }
        }
    };
    loop {
        let event = match reader.read_event() {
            Ok(Event::Eof) | Err(_) => break,
            Ok(event) => event,
        };
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                // a word's text is what comes before anything else inside it
                finish(&mut word, &mut out, num);
                match e.local_name().as_ref() {
                    "page" => {
                        num += 1;
                        out.insert(num, Vec::new());
                    }
                    "word" if matches!(event, Event::Start(_)) => {
                        let mut rect = [None; 4];
                        for a in e.attributes().with_checks(false).flatten() {
                            let side = match a.key.as_ref() {
                                "xMin" => 0,
                                "yMin" => 1,
                                "xMax" => 2,
                                "yMax" => 3,
                                _ => continue,
                            };
                            rect[side] = py::float(&a.value);
                        }
                        if let [Some(a), Some(b), Some(c), Some(d)] = rect {
                            word = Some(([a, b, c, d], String::new()));
                        }
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                if let Some((_, text)) = word.as_mut() {
                    text.push_str(&t.xml10_content());
                }
            }
            Event::CData(t) => {
                if let Some((_, text)) = word.as_mut() {
                    text.push_str(&t.xml10_content());
                }
            }
            Event::GeneralRef(name) => {
                if let Some((_, text)) = word.as_mut() {
                    match name.resolve_char_ref() {
                        Ok(Some(c)) => text.push(c),
                        _ => text.extend(match &*name {
                            "amp" => Some('&'),
                            "lt" => Some('<'),
                            "gt" => Some('>'),
                            "quot" => Some('"'),
                            "apos" => Some('\''),
                            _ => None,
                        }),
                    }
                }
            }
            Event::End(_) => finish(&mut word, &mut out, num),
            _ => {}
        }
    }
    finish(&mut word, &mut out, num);
    out
}

/// The words of pages `first` to `last`, from `pdftotext`, in units. `path`: a file for its output.
pub(super) fn words(
    pdf: &Path,
    first: i64,
    last: i64,
    path: &Path,
) -> Result<HashMap<i64, Vec<Word>>> {
    let (from, to) = (first.to_string(), last.to_string());
    run(
        "pdftotext",
        &[
            OsStr::new("-q"),
            OsStr::new("-bbox"),
            OsStr::new("-f"),
            OsStr::new(&from),
            OsStr::new("-l"),
            OsStr::new(&to),
            pdf.as_os_str(),
            path.as_os_str(),
        ],
    )?;
    Ok(parse_words_xml(
        &clean_xml(&read_text(path, "pdftotext")?),
        first,
    ))
}

/// Empties every `href="data:..."` as the drawing arrives. Pictures are written inline there and are most of the
/// bytes; only where they sit is needed, so they are never stored.
#[derive(Default)]
struct WithoutPictures {
    /// How much of [`Self::OPENING`] the last bytes matched.
    matched: usize,
    inside: bool,
}

impl WithoutPictures {
    const OPENING: &'static [u8] = br#"href="data:"#;

    fn keep(&mut self, mut chunk: &[u8], out: &mut Vec<u8>) {
        while !chunk.is_empty() {
            if self.inside {
                // skip to the closing quote, which is kept
                let Some(end) = chunk.iter().position(|&b| b == b'"') else {
                    return;
                };
                self.inside = false;
                chunk = &chunk[end..];
                continue;
            }
            if self.matched == 0 {
                // nothing can begin before the next `h`
                let next = chunk.iter().position(|&b| b == b'h');
                let (plain, rest) = chunk.split_at(next.unwrap_or(chunk.len()));
                out.extend_from_slice(plain);
                chunk = rest;
            }
            let Some((&byte, rest)) = chunk.split_first() else {
                return;
            };
            chunk = rest;
            out.push(byte);
            self.matched = match byte {
                b if b == Self::OPENING[self.matched] => self.matched + 1,
                b'h' => 1,
                _ => 0,
            };
            if self.matched == Self::OPENING.len() {
                out.truncate(out.len() - b"data:".len());
                self.matched = 0;
                self.inside = true;
            }
        }
    }
}

/// The drawing of one page as SVG, from `pdftocairo`, without the pictures themselves.
pub(super) fn page_svg(pdf: &Path, page: i64) -> Result<Vec<u8>> {
    let page = page.to_string();
    let mut filter = WithoutPictures::default();
    run_keeping(
        "pdftocairo",
        &[
            OsStr::new("-svg"),
            OsStr::new("-f"),
            OsStr::new(&page),
            OsStr::new("-l"),
            OsStr::new(&page),
            pdf.as_os_str(),
            OsStr::new("-"),
        ],
        TIMEOUT,
        MAX_OUTPUT,
        move |chunk, out| filter.keep(chunk, out),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_tool_is_stopped_after_its_time() {
        let started = Instant::now();
        let error = run_tool("sleep", &["30"], Duration::from_millis(200), 10).unwrap_err();
        assert!(error.to_string().contains("no result"), "{error}");
        // also when it has closed its output and goes on running
        let error = run_tool(
            "sh",
            &["-c", "exec >&-; exec sleep 30"],
            Duration::from_millis(200),
            10,
        )
        .unwrap_err();
        assert!(error.to_string().contains("no result"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_that_fails_or_says_too_much_is_an_error() {
        let limit = Duration::from_secs(10);
        assert_eq!(run_tool("printf", &["abc"], limit, 3).unwrap(), b"abc");
        assert!(run_tool("printf", &["abcd"], limit, 3).is_err());
        assert!(run_tool("yes", &["a"], limit, 1000).is_err());
        assert!(run_tool("false", &[] as &[&str], limit, 3).is_err());
        assert!(run_tool("no-such-tool-here", &["a"], limit, 3).is_err());
    }

    #[test]
    fn a_doctype_and_control_characters_are_removed() {
        let xml = "<!DOCTYPE a [<!ENTITY x 'y'>]><a>\u{1}b\tc\u{ffff}</a>";
        // what is left of an internal subset is not XML, so it cannot be expanded either
        assert_eq!(clean_xml(xml), "]><a>b\tc</a>");
        assert_eq!(
            clean_xml("<!DOCTYPE pdf2xml SYSTEM \"x.dtd\">\n<a/>"),
            "\n<a/>"
        );
    }

    #[test]
    fn page_boxes_are_read() {
        let out = "Page    1 MediaBox:     0.00     0.00   612.00   792.00\n\
                   Page    1 CropBox:      1.00     2.00   600.00   700.00\n\
                   Page    1 BleedBox:     0.00     0.00   612.00   792.00\n";
        let boxes = parse_boxes(out).unwrap();
        assert_eq!(boxes[&1].1, [1.0, 2.0, 600.0, 700.0]);
        assert!(parse_boxes("Page 1 MediaBox: 0 0 1 1\n").is_err());
        assert!(parse_boxes("Page 1 MediaBox: - 0 1 1\n").is_err());
    }

    #[test]
    fn pictures_are_dropped_however_the_drawing_is_cut_into_pieces() {
        let drawing = br##"<a xlink:href="data:image/png;base64,AAAA" hh href="#g1"/><i href="data:"/>hhref="data:x" h"##;
        let expected = br##"<a xlink:href="" hh href="#g1"/><i href=""/>hhref="" h"##;
        for size in 1..=drawing.len() {
            let (mut filter, mut out) = (WithoutPictures::default(), Vec::new());
            for chunk in drawing.chunks(size) {
                filter.keep(chunk, &mut out);
            }
            assert_eq!(out, expected, "pieces of {size}");
        }
    }

    #[test]
    fn text_runs_are_read() {
        let xml = r#"<pdf2xml><page number="3" width="918" height="1188">
<fontspec id="0" size="12.0" family="ABCDEF+Made-Heavy"/><fontspec id="1" size="9" family="Made"/>
<text top="1" left="2" width="3" height="4" font="0">  </text>
<text top="1" left="2" width="3" height="4" font="1">an &amp; <i><b>of&#64257;ce</b></i>&#160;x</text>
</page><page number="4" width="918" height="1188">
<text top="1" left="2" width="3" height="4" font="0">later</text></page></pdf2xml>"#;
        let pages = parse_text_xml(xml).unwrap();
        let run = &pages[&3].runs[0];
        assert_eq!((run.text.as_str(), run.order), ("an & office x", 1));
        assert_eq!((run.fam.as_str(), run.size, run.bold), ("Made", 9, true));
        let later = &pages[&4].runs[0];
        assert_eq!(
            (later.fam.as_str(), later.size, later.bold),
            ("Made-Heavy", 12, true)
        );
        assert!(parse_text_xml("<pdf2xml><page>").is_err());
    }

    #[test]
    fn words_are_read_leniently() {
        let xml =
            "<html><head><title>a < b</title></head><body><doc><page width=\"1\" height=\"1\">\n\
                   <word xMin=\"2\" yMin=\"4\" xMax=\"6\" yMax=\"8\">R&amp;D&#64257;</word>\n\
                   <word xMin=\"2\" yMin=\"4\" xMax=\"6\" yMax=\"8\"></word>\n\
                   </page><page></page></doc></body></html>";
        let words = parse_words_xml(xml, 5);
        assert_eq!(words[&5].len(), 1);
        let word = &words[&5][0];
        assert_eq!(
            (word.x1, word.y1, word.x2, word.y2, word.text.as_str()),
            (3.0, 6.0, 9.0, 12.0, "R&Dfi")
        );
        assert!(words[&6].is_empty());
    }
}
