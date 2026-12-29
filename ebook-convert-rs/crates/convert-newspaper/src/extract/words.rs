//! What `pdftohtml`'s runs need before layout: ligatures, the spacing `pdftotext` sees, and sideways type.

use std::sync::LazyLock;

use super::{Run, Vertical};
use crate::pattern::Pattern;
use crate::py;

/// A word of `pdftotext`, in units.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Word {
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub text: String,
}

/// Ligatures kept as one code point would hide the word from a search.
pub(super) fn translate_ligatures(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\u{fb00}' => out.push_str("ff"),
            '\u{fb01}' => out.push_str("fi"),
            '\u{fb02}' => out.push_str("fl"),
            '\u{fb03}' => out.push_str("ffi"),
            '\u{fb04}' => out.push_str("ffl"),
            '\u{fb05}' | '\u{fb06}' => out.push_str("st"),
            c => out.push(c),
        }
    }
    out
}

/// Whether a piece of text ends where `pdftohtml` and `pdftotext` cut words.
fn ligature_end(text: &str) -> bool {
    static END: LazyLock<Pattern> = LazyLock::new(|| {
        Pattern::new(r"(?:ffi|ffl|(?<![-\w])(?:fi|fl)|[a-z](?:fi|fl|ff))$")
            .expect("a fixed pattern")
    });
    END.is_match(text)
}

/// `pdftotext` too can cut a word after a ligature, with no space to be seen on the page: join those.
pub(super) fn mend(words: &[Word]) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::with_capacity(words.len());
    for w in words {
        match out.last_mut() {
            Some(a)
                if (w.y1 - a.y1).abs() < 1.0
                    && -2.0 < w.x1 - a.x2
                    && w.x1 - a.x2 < 0.04 * (a.y2 - a.y1)
                    && w.text.chars().next().is_some_and(char::is_lowercase)
                    && ligature_end(&a.text) =>
            {
                a.x2 = w.x2;
                a.text.push_str(&w.text);
            }
            _ => out.push(w.clone()),
        }
    }
    out
}

/// The words sorted by the height of their middle, for looking up those level with a run.
struct Level<'a> {
    words: Vec<&'a Word>,
    mids: Vec<f64>,
}

impl<'a> Level<'a> {
    fn new(words: &'a [Word]) -> Self {
        let mid = |w: &Word| (w.y1 + w.y2) / 2.0;
        let mut sorted: Vec<&Word> = words.iter().collect();
        sorted.sort_by(|a, b| py::order(mid(a), mid(b)));
        let mids = sorted.iter().map(|w| mid(w)).collect();
        Level {
            words: sorted,
            mids,
        }
    }

    fn near(&self, run: &Run) -> &[&'a Word] {
        let low = self.mids.partition_point(|&m| m < run.y - 1.0);
        let high = self.mids.partition_point(|&m| m <= run.y + run.h + 1.0);
        self.words.get(low..high).unwrap_or_default()
    }
}

/// `pdftohtml` splits ligatures ("fi rst"); take the spacing `pdftotext` sees when the letters agree.
pub(super) fn repair(runs: &mut [Run], words: &[Word]) {
    let level = Level::new(words);
    for r in runs {
        let mut mine: Vec<&Word> = level
            .near(r)
            .iter()
            .copied()
            .filter(|w| {
                let middle = (w.x1 + w.x2) / 2.0;
                r.x - 2.0 <= middle && middle <= r.x + r.w + 2.0
            })
            .collect();
        mine.sort_by(|a, b| py::order(a.x1, b.x1));
        let (Some(first), Some(last)) = (mine.first(), mine.last()) else {
            continue;
        };
        let mut text = first.text.clone();
        for pair in mine.windows(2) {
            if pair[1].x1 - pair[0].x2 >= 0.5 {
                text.push(' ');
            }
            text.push_str(&pair[1].text);
        }
        let letters = |s: &str| s.chars().filter(|&c| !py::is_space(c)).collect::<String>();
        if letters(&text) == letters(&r.text) {
            if r.text.ends_with(' ') {
                text.push(' ');
            }
            r.text = text;
            // the words' own extent: pdftohtml widens a run by its trailing space
            (r.x, r.w) = (first.x1, last.x2 - first.x1);
        }
    }
}

/// `pdftohtml` starts a new run after a ligature: mark a run that stops in the middle of a word on the page.
pub(super) fn glue(runs: &mut [Run], words: &[Word]) {
    let level = Level::new(words);
    for r in runs {
        if !ligature_end(py::rstrip(&r.text)) {
            continue;
        }
        let x = r.x + r.w;
        r.glue = level
            .near(r)
            .iter()
            .any(|w| w.x1 < x - 2.0 && w.x2 > x + 2.0);
    }
}

/// Type set on its side (mostly photo credits) comes out as one zero-width run a word, each word higher than the
/// one before. Gives the runs that are level, and the sideways lines.
pub(super) fn sideways(runs: Vec<Run>) -> (Vec<Run>, Vec<Vertical>) {
    let (level, mut turned): (Vec<Run>, Vec<Run>) = runs.into_iter().partition(|r| r.w >= 0.5);
    // what is neither wide enough nor narrow (no number at all) is dropped, as by the reference
    turned.retain(|r| r.w < 0.5);
    let key = |r: &Run| (r.x / 4.0).round_ties_even();
    turned.sort_by(|a, b| py::order(key(a), key(b)).then_with(|| py::order(-a.y, -b.y)));
    let mut lines: Vec<Vec<Run>> = Vec::new();
    for r in turned {
        match lines.last_mut() {
            Some(line)
                if line.last().is_some_and(|last| {
                    (r.x - last.x).abs() <= 4.0
                        && 0.0 <= last.y - r.y
                        && last.y - r.y <= 14.0 * py::max(r.h, 1.0)
                }) =>
            {
                line.push(r);
            }
            _ => lines.push(vec![r]),
        }
    }
    let out = lines
        .iter()
        .map(|words| {
            let x = words[0].x;
            let (mut size, mut top, mut bottom) = (words[0].h, words[0].y, words[0].y);
            for w in &words[1..] {
                (size, top, bottom) = (py::max(size, w.h), py::min(top, w.y), py::max(bottom, w.y));
            }
            Vertical {
                rect: [x - size, top, x + size, bottom + size],
                text: words
                    .iter()
                    .map(|w| py::split(&w.text).collect::<Vec<_>>().join(" "))
                    .collect::<Vec<_>>()
                    .join(" "),
            }
        })
        .collect();
    (level, out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(x: f64, y: f64, w: f64, text: &str) -> Run {
        Run {
            x,
            y,
            w,
            h: 16.0,
            fam: "Text".into(),
            size: 14,
            text: text.into(),
            order: 0,
            bold: false,
            glue: false,
        }
    }

    fn word(x1: f64, y1: f64, x2: f64, text: &str) -> Word {
        Word {
            x1,
            y1,
            x2,
            y2: y1 + 16.0,
            text: text.into(),
        }
    }

    #[test]
    fn ligatures_are_written_out() {
        assert_eq!(
            translate_ligatures("\u{fb00}\u{fb03}\u{fb04}\u{fb05}"),
            "ffffifflst"
        );
    }

    #[test]
    fn ligature_spacing_is_repaired() {
        let mut runs = [run(10.0, 10.0, 170.0, "the fi rst day ")];
        repair(
            &mut runs,
            &[
                word(10.0, 10.0, 30.0, "the"),
                word(34.0, 10.0, 39.0, "fi"),
                word(39.0, 10.0, 56.0, "rst"),
                word(60.0, 10.0, 80.0, "day"),
            ],
        );
        assert_eq!(runs[0].text, "the first day ");
        assert_eq!((runs[0].x, runs[0].w), (10.0, 70.0));
    }

    #[test]
    fn words_cut_after_a_ligature_are_joined() {
        let words = [
            word(0.0, 0.0, 10.0, "of fi"),
            word(10.0, 0.0, 20.0, "ce"),
            word(30.0, 0.0, 40.0, "more"),
        ];
        let joined: Vec<String> = mend(&words).into_iter().map(|w| w.text).collect();
        assert_eq!(joined, ["of fice", "more"]);
    }

    #[test]
    fn a_run_that_stops_inside_a_word_is_marked() {
        let mut runs = [run(0.0, 0.0, 20.0, "a fi "), run(0.0, 0.0, 20.0, "a fit")];
        glue(&mut runs, &[word(10.0, 0.0, 40.0, "final")]);
        assert_eq!([runs[0].glue, runs[1].glue], [true, false]);
    }

    #[test]
    fn sideways_words_become_lines() {
        let (level, turned) = sideways(vec![
            run(100.0, 200.0, 0.0, "made  "),
            run(5.0, 5.0, 50.0, "level"),
            run(101.0, 170.0, 0.0, "up"),
            run(300.0, 170.0, 0.0, "apart"),
        ]);
        assert_eq!(level.len(), 1);
        assert_eq!(turned[0].text, "made up");
        assert_eq!(turned[0].rect, [84.0, 170.0, 116.0, 216.0]);
        assert_eq!(turned[1].text, "apart");
    }
}
