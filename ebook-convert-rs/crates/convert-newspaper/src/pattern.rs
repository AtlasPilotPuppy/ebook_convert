//! Regular expressions written for Python's `re`, run by `fancy-regex` with Python's meaning.
//!
//! Profiles are shared with the Python parser, so their patterns are translated, not rewritten. What differs:
//! `\w`, `\s` and `\b` (which characters make a word or a space), `$` (Python's also matches before a final
//! newline), literal `[`, `&` and `~` inside a class, and `{,n}`. Anything not understood is an error.
//!
//! One difference is left: ignoring case, Python also takes the Turkish `\u{130}` and `\u{131}` for `i`.

use fancy_regex::{Captures, Regex, RegexBuilder};

use crate::{Error, Result};

/// Python's `\w`: letters, numbers of every kind and the underscore. No combining marks.
const WORD: &str = r"\p{L}\p{N}_";
/// Python's `\s`: what `str.isspace` accepts.
const SPACE: &str = r"\t-\r\x{1C}-\x{20}\x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}";
/// How far a search may back up. Far above what a line of print needs; it ends a runaway pattern.
const BACKTRACK_LIMIT: usize = 10_000_000;

/// A compiled pattern.
#[derive(Debug, Clone)]
pub struct Pattern {
    source: String,
    regex: Regex,
}

impl Pattern {
    /// Compiles a pattern in Python's syntax.
    pub fn new(source: &str) -> Result<Self> {
        Self::compile(source, translate(source)?)
    }

    /// The same, searching without regard to case (`re.I`).
    pub fn ignoring_case(source: &str) -> Result<Self> {
        Self::compile(source, format!("(?i){}", translate(source)?))
    }

    fn compile(source: &str, translated: String) -> Result<Self> {
        let regex = RegexBuilder::new(&translated)
            .backtrack_limit(BACKTRACK_LIMIT)
            .build()
            .map_err(|e| Error::Pattern {
                pattern: source.to_owned(),
                reason: e.to_string(),
            })?;
        Ok(Pattern {
            source: source.to_owned(),
            regex,
        })
    }

    /// The pattern as written.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// `re.search(pattern, text) is not None`.
    pub fn is_match(&self, text: &str) -> bool {
        self.regex.is_match(text).unwrap_or_else(|e| {
            log::warn!("pattern {:?} given up: {e}", self.source);
            false
        })
    }

    /// `re.sub(pattern, with, text)` for a pattern that cannot match nothing and a replacement with no groups.
    pub fn replace_all(&self, text: &str, with: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut done = 0;
        for found in self.regex.find_iter(text) {
            match found {
                Ok(m) => {
                    out.push_str(&text[done..m.start()]);
                    out.push_str(with);
                    done = m.end();
                }
                Err(e) => {
                    log::warn!("pattern {:?} given up: {e}", self.source);
                    break;
                }
            }
        }
        out.push_str(&text[done..]);
        out
    }

    /// `re.findall(pattern, text)` for a pattern without groups.
    pub fn find_all<'t>(&self, text: &'t str) -> Vec<&'t str> {
        let mut out = Vec::new();
        for found in self.regex.find_iter(text) {
            match found {
                Ok(m) => out.push(m.as_str()),
                Err(e) => {
                    log::warn!("pattern {:?} given up: {e}", self.source);
                    break;
                }
            }
        }
        out
    }

    /// `re.search(pattern, text)`: the first match with its groups.
    pub fn captures<'t>(&self, text: &'t str) -> Option<Captures<'t, str>> {
        self.regex.captures(text).unwrap_or_else(|e| {
            log::warn!("pattern {:?} given up: {e}", self.source);
            None
        })
    }
}

struct Translator<'a> {
    source: &'a str,
    chars: Vec<char>,
    at: usize,
    out: String,
}

impl Translator<'_> {
    fn error(&self, reason: &str) -> Error {
        Error::Pattern {
            pattern: self.source.to_owned(),
            reason: reason.to_owned(),
        }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.at).copied()
    }

    fn next(&mut self) -> Option<char> {
        let c = self.peek();
        self.at += 1;
        c
    }

    fn eat(&mut self, expected: char) -> bool {
        let found = self.peek() == Some(expected);
        if found {
            self.at += 1;
        }
        found
    }

    /// A character that stands for itself, in or out of a class.
    fn literal(&mut self, c: char) {
        if r"\.+*?()|[]{}^$#&-~".contains(c) {
            self.out.push('\\');
        }
        self.out.push(c);
    }

    fn hex(&mut self, digits: usize) -> Result<char> {
        let mut value = 0;
        for _ in 0..digits {
            let digit = self.next().and_then(|c| c.to_digit(16));
            value = value * 16 + digit.ok_or_else(|| self.error("bad hex escape"))?;
        }
        char::from_u32(value).ok_or_else(|| self.error("not a character"))
    }

    /// What follows a backslash.
    fn escape(&mut self, in_class: bool) -> Result<()> {
        let c = self.next().ok_or_else(|| self.error("ends in \\"))?;
        match c {
            'd' | 'D' => {
                self.out.push('\\');
                self.out.push(c);
            }
            's' if in_class => self.out.push_str(SPACE),
            'w' if in_class => self.out.push_str(WORD),
            's' => self.out.push_str(&format!("[{SPACE}]")),
            'S' => self.out.push_str(&format!("[^{SPACE}]")),
            'w' => self.out.push_str(&format!("[{WORD}]")),
            'W' => self.out.push_str(&format!("[^{WORD}]")),
            'b' if in_class => self.out.push_str(r"\x{8}"),
            'b' => self.out.push_str(&format!(
                "(?:(?<=[{WORD}])(?![{WORD}])|(?<![{WORD}])(?=[{WORD}]))"
            )),
            'B' if !in_class => self.out.push_str(&format!(
                "(?:(?<=[{WORD}])(?=[{WORD}])|(?<![{WORD}])(?![{WORD}]))"
            )),
            'A' if !in_class => self.out.push_str(r"\A"),
            'Z' if !in_class => self.out.push_str(r"\z"),
            'n' | 'r' | 't' | 'f' | 'v' => {
                self.out.push('\\');
                self.out.push(c);
            }
            'a' => self.out.push_str(r"\x{7}"),
            'x' | 'u' | 'U' => {
                let digits = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                let found = self.hex(digits)?;
                self.literal(found);
            }
            '1'..='9' if !in_class => {
                self.out.push('\\');
                self.out.push(c);
            }
            c if c.is_ascii_alphanumeric() => return Err(self.error("unsupported escape")),
            c => self.literal(c),
        }
        Ok(())
    }

    /// The rest of a class, after its `[`.
    fn class(&mut self) -> Result<()> {
        self.out.push('[');
        if self.eat('^') {
            self.out.push('^');
        }
        if self.eat(']') {
            self.out.push_str(r"\]");
        }
        loop {
            match self
                .next()
                .ok_or_else(|| self.error("unterminated class"))?
            {
                ']' => break,
                '\\' => self.escape(true)?,
                c @ ('[' | '&' | '~') => self.literal(c),
                // two hyphens would mean a difference of sets
                '-' if self.peek() == Some('-') => self.literal('-'),
                c => self.out.push(c),
            }
        }
        self.out.push(']');
        Ok(())
    }

    /// `{` is a repeat count when digits and at most one comma lead to `}`, else a plain character.
    fn brace(&mut self) {
        let rest = &self.chars[self.at..];
        let length = rest
            .iter()
            .position(|&c| !(c.is_ascii_digit() || c == ','))
            .unwrap_or(rest.len());
        let body: String = rest[..length].iter().collect();
        let counted =
            rest.get(length) == Some(&'}') && body.matches(',').count() <= 1 && (!body.is_empty());
        if !counted {
            self.out.push_str(r"\{");
            return;
        }
        self.out.push('{');
        if body.starts_with(',') {
            self.out.push('0');
        }
        self.out.push_str(&body);
        self.out.push('}');
        self.at += length + 1;
    }

    fn group(&mut self) -> Result<()> {
        if self.chars[self.at..].starts_with(&['?', '#']) {
            while self.next().ok_or_else(|| self.error("open comment"))? != ')' {}
            return Ok(());
        }
        // flags that change how a pattern reads are not translated
        if self.peek() == Some('?') {
            let flags = self.chars[self.at + 1..]
                .iter()
                .take_while(|c| c.is_ascii_alphabetic() || **c == '-');
            if flags.clone().any(|c| matches!(c, 'a' | 'L' | 'x')) {
                return Err(self.error("unsupported flag"));
            }
        }
        self.out.push('(');
        Ok(())
    }

    fn run(mut self) -> Result<String> {
        while let Some(c) = self.next() {
            match c {
                '\\' => self.escape(false)?,
                '[' => self.class()?,
                '(' => self.group()?,
                '{' => self.brace(),
                '}' => self.out.push_str(r"\}"),
                '$' => self.out.push_str(r"(?=\n?\z)"),
                c => self.out.push(c),
            }
        }
        Ok(self.out)
    }
}

fn translate(source: &str) -> Result<String> {
    Translator {
        source,
        chars: source.chars().collect(),
        at: 0,
        out: String::with_capacity(source.len()),
    }
    .run()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finds(pattern: &str, text: &str) -> bool {
        Pattern::new(pattern).unwrap().is_match(text)
    }

    #[test]
    fn a_word_is_what_python_calls_one() {
        // a superscript is part of a word, a combining mark is not
        assert!(finds(r"^\w+$", "x\u{b2}_9"));
        assert!(!finds(r"^\w+$", "e\u{301}"));
        assert!(!finds(r"\bx\b", "x\u{bd}"));
        assert!(finds(r"\bx\b", "x\u{301}"));
        assert!(finds(r"a\Bb", "ab"));
        assert!(finds(r"^[^\W\d_]-$", "q-"));
        assert!(!finds(r"^[^\W\d_]-$", "4-"));
        assert!(finds(r"^[\W_]*x$", "_- x"));
    }

    #[test]
    fn spaces_and_ends_follow_python() {
        assert!(finds(r"a\sb", "a\u{1f}b"));
        assert!(finds(r"^[^\s]+$", "ab"));
        assert!(!finds(r"^\S+$", "a\u{a0}b"));
        assert!(finds(r"ab$", "ab\n"));
        assert!(!finds(r"ab$", "ab\n\n"));
        assert!(!finds(r"ab\Z", "ab\n"));
    }

    #[test]
    fn classes_and_braces_keep_their_python_meaning() {
        assert!(finds(r"^[^\s/<>\[\]()]+$", "a-b"));
        assert!(finds(r"^[[a]+$", "[a"));
        assert!(finds(r"^[]a&~]+$", "]a&~"));
        assert!(finds(r"^a{,2}$", "aa"));
        assert!(finds(r"^a{x}$", "a{x}"));
        assert!(finds("\u{2019}|\\u201d", "\u{201d}"));
        assert!(finds(r"(?<![-\w])(?:fi|fl)$", "a fl"));
        assert!(!finds(r"(?<![-\w])(?:fi|fl)$", "a-fl"));
        assert!(!finds(r"(?!)", ""));
        assert!(finds(r"(?i:page\s+)(\d+)(?# a note)", "PAGE 4"));
        assert!(Pattern::ignoring_case("sports").unwrap().is_match("SPORTS"));
    }

    #[test]
    fn what_is_not_understood_is_refused() {
        for bad in [r"\q", r"(?x)a b", "[a", "(", r"a\"] {
            assert!(Pattern::new(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_runaway_pattern_ends() {
        let pattern = Pattern::new(r"^(a|a)*\1b$").unwrap();
        assert!(!pattern.is_match(&"a".repeat(60)));
    }
}
