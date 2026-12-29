//! The few places where Python and Rust differ in ways that would change a result.

use std::cmp::Ordering;
use std::hash::Hash;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

/// Python's `str.isspace`: Unicode white space and the four information separators.
pub(crate) fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// `text.split()`.
pub(crate) fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_space).filter(|piece| !piece.is_empty())
}

/// `text.strip()`.
pub(crate) fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `text.rstrip()`.
pub(crate) fn rstrip(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

/// `min(a, b)`: the first unless the second is smaller.
pub(crate) fn min(a: f64, b: f64) -> f64 {
    if b < a {
        b
    } else {
        a
    }
}

/// `max(a, b)`: the first unless the second is larger.
pub(crate) fn max(a: f64, b: f64) -> f64 {
    if b > a {
        b
    } else {
        a
    }
}

/// The order Python's sort gives numbers: `-0.0` equals `0.0`. Numbers that are none, which a PDF cannot be
/// trusted not to produce, go last, so that the order stays total.
pub(crate) fn order(a: f64, b: f64) -> Ordering {
    a.partial_cmp(&b)
        .unwrap_or_else(|| a.is_nan().cmp(&b.is_nan()))
}

/// `a // b` for floats: the floor of the exact quotient, which `(a / b).floor()` is not always.
pub(crate) fn floordiv(a: f64, b: f64) -> f64 {
    let remainder = a % b;
    let mut quotient = (a - remainder) / b;
    if remainder != 0.0 && (b < 0.0) != (remainder < 0.0) {
        quotient -= 1.0;
    }
    let floor = quotient.floor();
    if quotient - floor > 0.5 {
        floor + 1.0
    } else {
        floor
    }
}

/// `c.isalpha()`: a letter. `char::is_alphabetic` also takes marks and letter-like numbers.
pub(crate) fn is_alpha(c: char) -> bool {
    static LETTER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{L}$").expect("constant"));
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    LETTER.is_match(c.encode_utf8(&mut [0; 4]))
}

/// `c.isdigit()`: a decimal digit, or a number set as one (superscript, circled).
pub(crate) fn is_digit(c: char) -> bool {
    static DIGIT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^[\p{Nd}\x{B2}\x{B3}\x{B9}\x{1369}-\x{1371}\x{19DA}\x{2070}\x{2074}-\x{2079}\x{2080}-\x{2089}",
            r"\x{2460}-\x{2468}\x{2474}-\x{247C}\x{2488}-\x{2490}\x{24EA}\x{24F5}-\x{24FD}\x{24FF}",
            r"\x{2776}-\x{277E}\x{2780}-\x{2788}\x{278A}-\x{2792}\x{10A40}-\x{10A43}\x{10E60}-\x{10E68}",
            r"\x{11052}-\x{1105A}\x{1F100}-\x{1F10A}]$"
        ))
        .expect("constant")
    });
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    DIGIT.is_match(c.encode_utf8(&mut [0; 4]))
}

/// `int(text)` for a text of decimal digits of any script; `None` for anything else.
pub(crate) fn int(text: &str) -> Option<i64> {
    static DECIMAL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\p{Nd}$").expect("constant"));
    let decimal = |c: char| DECIMAL.is_match(c.encode_utf8(&mut [0; 4]));
    let mut value: i64 = 0;
    for c in text.chars() {
        let digit = if c.is_ascii() {
            c.to_digit(10)?
        } else if decimal(c) {
            // the decimal digits of a script are ten characters in a row, from its zero
            let before = (0..u32::from(c))
                .rev()
                .take_while(|&p| char::from_u32(p).is_some_and(decimal))
                .count();
            (before % 10) as u32
        } else {
            return None;
        };
        value = value.checked_mul(10)?.checked_add(i64::from(digit))?;
    }
    (!text.is_empty()).then_some(value)
}

/// `c.isalnum()`: a letter or a number of any kind.
pub(crate) fn is_alnum(c: char) -> bool {
    static EITHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}]$").expect("constant"));
    if c.is_ascii() {
        return c.is_ascii_alphanumeric();
    }
    EITHER.is_match(c.encode_utf8(&mut [0; 4]))
}

/// The letters that have a case of their own for the start of a word.
fn is_title(c: char) -> bool {
    matches!(c, '\u{1c5}' | '\u{1c8}' | '\u{1cb}' | '\u{1f2}' | '\u{1f88}'..='\u{1f8f}'
        | '\u{1f98}'..='\u{1f9f}' | '\u{1fa8}'..='\u{1faf}' | '\u{1fbc}' | '\u{1fcc}' | '\u{1ffc}')
}

/// `text.isupper()`: at least one capital and no small or title-case letter.
pub(crate) fn is_upper(text: &str) -> bool {
    let mut found = false;
    for c in text.chars() {
        if c.is_lowercase() || is_title(c) {
            return false;
        }
        found |= c.is_uppercase();
    }
    found
}

/// `text.title()`: a capital where a word of cased letters starts, small letters after it.
pub(crate) fn title(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut inside = false;
    let mut one = [0; 4];
    for c in text.chars() {
        if inside {
            out.extend(c.to_lowercase());
        } else {
            out.push_str(&capitalize(c.encode_utf8(&mut one)));
        }
        inside = c.is_lowercase() || c.is_uppercase() || is_title(c);
    }
    out
}

/// `word.capitalize()`.
pub(crate) fn capitalize(word: &str) -> String {
    let mut letters = word.chars();
    let Some(first) = letters.next() else {
        return String::new();
    };
    let start = match first {
        '\u{1c4}'..='\u{1c6}' => "\u{1c5}".to_owned(),
        '\u{1c7}'..='\u{1c9}' => "\u{1c8}".to_owned(),
        '\u{1ca}'..='\u{1cc}' => "\u{1cb}".to_owned(),
        '\u{1f1}'..='\u{1f3}' => "\u{1f2}".to_owned(),
        _ => {
            // a capital of several letters, such as of a ligature, is written with one capital
            let mut upper = first.to_uppercase();
            let head = upper.next().unwrap_or(first);
            std::iter::once(head)
                .chain(upper.flat_map(char::to_lowercase))
                .collect()
        }
    };
    start + &letters.as_str().to_lowercase()
}

/// `min(items, key=...)`: the first of the smallest.
pub(crate) fn first_min<T>(
    items: impl IntoIterator<Item = T>,
    mut compare: impl FnMut(&T, &T) -> Ordering,
) -> Option<T> {
    items.into_iter().reduce(|best, item| {
        if compare(&item, &best) == Ordering::Less {
            item
        } else {
            best
        }
    })
}

/// `" ".join(text.split())`.
pub(crate) fn spaced(text: &str) -> String {
    split(text).collect::<Vec<_>>().join(" ")
}

/// `text[:1].islower()`.
pub(crate) fn starts_lower(text: &str) -> bool {
    text.chars().next().is_some_and(char::is_lowercase)
}

/// `len(text)`: characters, not bytes.
pub(crate) fn length(text: &str) -> usize {
    text.chars().count()
}

/// `max(items, key=...)`: the first of the largest. `Iterator::max_by` gives the last.
pub(crate) fn first_max<T>(
    items: impl IntoIterator<Item = T>,
    mut compare: impl FnMut(&T, &T) -> Ordering,
) -> Option<T> {
    items.into_iter().reduce(|best, item| {
        if compare(&item, &best) == Ordering::Greater {
            item
        } else {
            best
        }
    })
}

/// `Counter(...).most_common(1)`: the largest total, the first seen among equals.
pub(crate) fn most_common<K: Hash + Eq>(items: impl IntoIterator<Item = (K, usize)>) -> Option<K> {
    let mut totals: IndexMap<K, usize> = IndexMap::new();
    for (key, count) in items {
        *totals.entry(key).or_default() += count;
    }
    first_max(totals, |a, b| a.1.cmp(&b.1)).map(|(key, _)| key)
}

fn sorted(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut values: Vec<f64> = values.into_iter().collect();
    values.sort_by(|a, b| order(*a, *b));
    values
}

/// `statistics.median`; `None` for no values.
pub(crate) fn median(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let values = sorted(values);
    let middle = values.len() / 2;
    match values.len() % 2 {
        1 => Some(values[middle]),
        _ if values.is_empty() => None,
        _ => Some((values[middle - 1] + values[middle]) / 2.0),
    }
}

/// `statistics.median_low`: the lower of the two middle values.
pub(crate) fn median_low(values: impl IntoIterator<Item = f64>) -> Option<f64> {
    let values = sorted(values);
    values.get(values.len().checked_sub(1)? / 2).copied()
}

/// `re.escape(text)`.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\u{b}\u{c}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `float(text)` for the forms a PDF tool writes.
pub(crate) fn float(text: &str) -> Option<f64> {
    strip(text).parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitting_follows_python() {
        assert_eq!(
            split(" a\u{1c}b\u{a0}c ").collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(rstrip("a \u{1f}"), "a");
        assert_eq!(strip("\u{3000}a b\n"), "a b");
    }

    #[test]
    fn floor_division_uses_the_exact_quotient() {
        assert_eq!(floordiv(-0.5, 20.0), -1.0);
        // the quotient rounds up to 1.0, the floor of the exact one is 0
        let below = 0.1 * 3.0;
        assert_eq!(floordiv(1.0, 0.1), 9.0);
        assert_eq!(floordiv(below, 0.1), 3.0);
    }

    #[test]
    fn ties_go_to_the_first_seen() {
        let found = first_max([(1, 'a'), (2, 'b'), (2, 'c')], |a, b| a.0.cmp(&b.0));
        assert_eq!(found, Some((2, 'b')));
        assert_eq!(most_common([("x", 1), ("y", 3), ("x", 2)]), Some("x"));
        assert_eq!(most_common::<u8>([]), None);
        assert_eq!(most_common([("z", 0)]), Some("z"));
    }

    #[test]
    fn medians_follow_python() {
        assert_eq!(median([4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median([3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median_low([4.0, 1.0, 3.0, 2.0]), Some(2.0));
        assert_eq!((median([]), median_low([])), (None, None));
    }

    #[test]
    fn letters_digits_and_lengths_follow_python() {
        assert!(is_alpha('q') && is_alpha('\u{e9}') && is_alpha('\u{915}'));
        // a vowel sign and a letter-like number are alphabetic to Rust, not to Python
        assert!(!is_alpha('\u{93e}') && !is_alpha('\u{2160}'));
        assert!(is_digit('7') && is_digit('\u{b2}') && is_digit('\u{96b}'));
        assert!(!is_digit('\u{bd}') && !is_digit('\u{2160}'));
        assert_eq!(length("\u{e9}\u{2014}"), 2);
        assert!(starts_lower("\u{e9}a") && !starts_lower("Ab") && !starts_lower(""));
    }

    #[test]
    fn numbers_are_read_in_any_script() {
        assert_eq!(int("042"), Some(42));
        assert_eq!(int("\u{967}\u{968}"), Some(12));
        // the mathematical digits are several tens in a row
        assert_eq!(int("\u{1d7d9}"), Some(1));
        assert_eq!((int(""), int("4a"), int("\u{b2}")), (None, None, None));
    }

    #[test]
    fn capitals_follow_python() {
        assert!(is_upper("A1 B.") && !is_upper("12") && !is_upper("Ab") && !is_upper("\u{1c5}"));
        assert_eq!(capitalize("o'BRIEN"), "O'brien");
        assert_eq!(capitalize("\u{fb01}ELD"), "Field");
        assert_eq!(capitalize(""), "");
        assert!(is_alnum('7') && is_alnum('\u{bd}') && !is_alnum('-'));
        assert_eq!(
            first_min([(2, 'a'), (1, 'b'), (1, 'c')], |a, b| a.0.cmp(&b.0)),
            Some((1, 'b'))
        );
        assert_eq!(spaced(" a  b\n"), "a b");
    }

    #[test]
    fn min_and_max_keep_the_first_of_equals() {
        assert!(min(0.0, -0.0).is_sign_positive());
        assert!(max(-0.0, 0.0).is_sign_negative());
        assert_eq!(order(f64::NAN, 1.0), Ordering::Greater);
        assert_eq!(order(-0.0, 0.0), Ordering::Equal);
    }
}
