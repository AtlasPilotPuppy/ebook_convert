//! Page labels and "continued on / from" pointers: what one page shows of them, and the labels of a whole issue
//! settled from that. Joining the parts of a story is in [`crate::stitch`].

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use crate::lines::Line;
use crate::page::PageResult;
use crate::pattern::Pattern;
use crate::profile::Profile;
use crate::py;

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

const MONTHS: &str = r"(?:jan|feb|mar|apr|may|june?|july?|aug|sep|oct|nov|dec)[a-z]*\.?";

static PAGE_WORD: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)\bpages?\b|[\s.]"));
static FOLLOWING: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)follow|next"));
static PRECEDING: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)preced|previous"));
static P_NUMBER: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?i)^p(?=\d)"));
static DATES: LazyLock<Pattern> = LazyLock::new(|| {
    constant(&format!(
        r"(?i)\b{MONTHS}\s*\d{{1,2}}\b|\b\d{{1,2}}\s+{MONTHS}|\b(19|20)\d\d\b|[$₹]\s?\d+[.\d]*"
    ))
});
/// A date inside a running head, which is not its page number.
static MONTH_DAY: LazyLock<Pattern> =
    LazyLock::new(|| constant(&format!(r"(?i){MONTHS}\s*\d{{1,2}}|(19|20)\d\d")));
static SECTION_LETTER: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"\b(?i:section)\s+([A-Z]{1,2})\b"));
static FIRST_NUMBER: LazyLock<Pattern> = LazyLock::new(|| constant(r"^(\d{1,3})\b"));
static LAST_NUMBER: LazyLock<Pattern> = LazyLock::new(|| constant(r"\b(\d{1,3})$"));
static LETTERED: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"\b(\d{1,2}[A-Z]{1,2}|[A-HJ-Z]\s?\d{1,2})\b"));
static ALONE: LazyLock<Pattern> = LazyLock::new(|| constant(r"\A(?:\W*(\d{1,3})\W*)\Z"));
static AT_AN_END: LazyLock<Pattern> = LazyLock::new(|| constant(r"^(\d{1,3})\b|\b(\d{1,3})$"));
static LEAD: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"(?i)^(?:\W*(see|continued|please|turn|from|→|»)\b|\W*[→»])"));

/// The whole of a label that is a number with a part's letters before or after it.
static PART: LazyLock<Pattern> =
    LazyLock::new(|| constant(r"\A(?:([A-Z]{0,2})(\d{1,3})([A-Z]{0,2}))\Z"));
/// A label of a part lettered `A`.
static IN_PART_A: LazyLock<Pattern> = LazyLock::new(|| constant(r"\AA\d"));

/// A page label taken apart.
struct Part<'a> {
    before: &'a str,
    number: i64,
    after: &'a str,
}

impl<'a> Part<'a> {
    fn of(label: &'a str) -> Option<Self> {
        let found = PART.captures(label)?;
        let group = |i| found.get(i).map_or("", |m| m.as_str());
        Some(Part {
            before: group(1),
            number: py::int(group(2))?,
            after: group(3),
        })
    }

    /// The part's letters, empty where the label has none.
    fn letters(&self) -> &'a str {
        if self.before.is_empty() {
            self.after
        } else {
            self.before
        }
    }

    fn numbered(&self, number: i64) -> String {
        format!("{}{number}{}", self.before, self.after)
    }
}

/// The letters of the part of the paper a label is in; empty for a label with none, or no label.
pub fn part_letters(label: &str) -> String {
    Part::of(label).map_or_else(String::new, |p| p.letters().to_owned())
}

/// The label of a page, empty where it has none.
fn folio_of(page: &PageResult) -> &str {
    page.folio.as_deref().unwrap_or("")
}

fn all_digits(label: &str) -> bool {
    !label.is_empty() && label.chars().all(py::is_digit)
}

/// Gives every page a label before pointers are followed: the one printed on it, else counted on from a
/// neighbour, else its number in the file.
pub fn settle(pages: &mut BTreeMap<i64, PageResult>) {
    let mut read: BTreeSet<i64> = pages
        .iter()
        .filter(|(_, p)| !folio_of(p).is_empty())
        .map(|(&n, _)| n)
        .collect();
    let numbers: Vec<i64> = pages.keys().copied().collect();
    // a section's front prints no label (or a bare digit from an index is taken for one): the page behind it tells
    for &n in numbers.iter().rev() {
        let next = n + 1;
        if !read.contains(&next) {
            continue;
        }
        let Some(behind) = pages.get(&next).and_then(|p| Part::of(folio_of(p))) else {
            continue;
        };
        if behind.letters().is_empty() || behind.number < 2 {
            continue;
        }
        let label = behind.numbered(behind.number - 1);
        if let Some(page) = pages.get_mut(&n) {
            if !read.contains(&n) || all_digits(folio_of(page)) {
                page.folio = Some(label);
                read.insert(n);
            }
        }
    }
    let lettered = read.iter().any(|n| IN_PART_A.is_match(folio_of(&pages[n])));
    // Unlettered papers print no number on the front, and advertisement pages may be wrapped round it: the front is
    // the first page with stories, and what comes before it has no number a pointer could name
    let mut front = None;
    if let Some(&first) = read.first() {
        if !lettered && read.iter().all(|n| all_digits(folio_of(&pages[n]))) {
            front = pages
                .iter()
                .find(|(&n, p)| n < first && !p.articles.is_empty())
                .map(|(&n, _)| n);
            if py::int(folio_of(&pages[&first])).is_some_and(|number| number < 2) {
                front = None;
            }
        }
    }
    let mut previous: Option<(i64, String)> = None;
    for (&n, page) in pages.iter_mut() {
        if folio_of(page).is_empty() {
            let label = match front.filter(|&front| n <= front) {
                Some(front) if n == front => "1".to_owned(),
                Some(_) => String::new(),
                None if n == 1 => (if lettered { "A1" } else { "1" }).to_owned(),
                None => previous
                    .as_ref()
                    .and_then(|(at, label)| {
                        let part = Part::of(label)?;
                        Some(part.numbered(part.number.saturating_add(n - at)))
                    })
                    .unwrap_or_else(|| n.to_string()),
            };
            page.folio = Some(label);
        }
        previous = Some((n, folio_of(page).to_owned()));
    }
}

/// The page number a label refers to, looking forward (continued on) or back (continued from) from page `after`.
pub fn page_of(pages: &BTreeMap<i64, PageResult>, want: &str, after: i64) -> Option<i64> {
    match want {
        "next" => Some(after.saturating_add(1)),
        "prev" => Some(after.saturating_sub(1)),
        _ => {
            let named = || {
                pages
                    .iter()
                    .filter(|(_, p)| p.folio.as_deref() == Some(want))
                    .map(|(&n, _)| n)
            };
            named().find(|&n| n > after).or_else(|| named().next_back())
        }
    }
}

/// A page label as printed, made comparable: `Page A4` is `A4`, `following page` is `next`.
pub fn label(value: &str) -> String {
    let v = PAGE_WORD.replace_all(value, "");
    if v.is_empty() || FOLLOWING.is_match(&v) {
        return "next".to_owned();
    }
    if PRECEDING.is_match(&v) {
        return "prev".to_owned();
    }
    let v = P_NUMBER.replace_all(&v, ""); // "P4" means page 4
    if v.to_lowercase() == "one" {
        "A1".to_owned()
    } else {
        v.to_uppercase()
    }
}

/// The first group of a match that says anything.
fn group_of(pattern: &Pattern, text: &str) -> Option<String> {
    let found = pattern.captures(text)?;
    found
        .iter()
        .skip(1)
        .flatten()
        .map(|m| m.as_str())
        .find(|s| !s.is_empty())
        .map(str::to_owned)
}

/// "4 ... | Section A | ...": the letter is named beside a bare page number.
fn sectioned(lines: &[&Line]) -> Option<String> {
    lines.iter().find_map(|line| {
        let named = group_of(&SECTION_LETTER, &line.text)?;
        let rest = DATES.replace_all(&line.text, " ");
        let rest = py::strip(&rest);
        let number = group_of(&FIRST_NUMBER, rest).or_else(|| group_of(&LAST_NUMBER, rest))?;
        Some(named + &number)
    })
}

/// A number that stands alone, or at an end of a line that reaches to a side of the page.
fn bare_number(line: &Line, width: f64) -> Option<String> {
    if let Some(found) = group_of(&ALONE, &line.text) {
        return Some(found);
    }
    if !(line.x < 0.15 * width || line.x2 > 0.85 * width) {
        return None;
    }
    let undated = MONTH_DAY.replace_all(&line.text, "");
    group_of(&AT_AN_END, py::strip(&undated))
}

/// The page label and the section name the running head gives, where it gives them.
pub fn folio(head: &[&Line], width: f64, profile: &Profile) -> (Option<String>, Option<String>) {
    let text = head
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    // "from Page A1" under the running head names another page, not this one
    let lines: Vec<&Line> = head
        .iter()
        .copied()
        .filter(|l| find(&l.text, profile).is_none())
        .collect();
    let joined = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let clean = DATES.replace_all(&joined, " ");
    let found = sectioned(&lines)
        .or_else(|| group_of(&LETTERED, &clean).map(|m| m.replace(' ', "")))
        .or_else(|| lines.iter().find_map(|l| bare_number(l, width)));
    // "03" is the page that pointers call 3
    let found = match found {
        Some(f) if !f.is_empty() && f.chars().all(py::is_digit) => {
            Some(f.trim_start_matches('0').to_owned()).filter(|f| !f.is_empty())
        }
        other => other,
    };
    (found, section_name(&text, profile))
}

/// The section a running head names: by the code some sections print at the top of the page, else by its name.
fn section_name(text: &str, profile: &Profile) -> Option<String> {
    if !profile.section_codes.is_empty() {
        let codes: Vec<String> = profile
            .section_codes
            .keys()
            .map(|k| py::escape(k))
            .collect();
        match Pattern::new(&format!(r"\b({})\b", codes.join("|"))) {
            Ok(pattern) => {
                if let Some(code) = pattern.captures(text).and_then(|c| c.get(1)) {
                    if let Some(name) = profile.section_codes.get(code.as_str()) {
                        return Some(name.clone());
                    }
                }
            }
            Err(e) => log::warn!("section codes are not used: {e}"),
        }
    }
    let found = profile.sections_ignoring_case.captures(text)?;
    let name = found.get(0)?.as_str();
    Some(
        name.trim_matches([' ', '|', '\u{2022}', '\u{b7}'])
            .to_uppercase(),
    )
}

/// Which way a pointer points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// "Continued from page N".
    In,
    /// "Continued on page N".
    Out,
}

/// A continuation pointer found on a line.
#[derive(Debug, Clone, PartialEq)]
pub struct Pointer {
    /// Which way it points.
    pub direction: Direction,
    /// The page label named.
    pub target: String,
    /// What of the line is not the pointer; empty when the whole line is.
    pub left: String,
}

/// The pointer the line carries, if it carries one.
pub fn find(text: &str, profile: &Profile) -> Option<Pointer> {
    let sides = [
        (Direction::In, &profile.jump_in),
        (Direction::Out, &profile.jump_out),
    ];
    for (direction, pattern) in sides {
        let Some(found) = pattern.captures(text) else {
            continue;
        };
        let Some(whole) = found.get(0) else {
            continue;
        };
        let named = found
            .iter()
            .skip(1)
            .flatten()
            .map(|m| m.as_str())
            .find(|s| !s.is_empty());
        let target = label(named.unwrap_or(""));
        let rest = format!("{} {}", &text[..whole.start()], &text[whole.end()..]);
        let mut rest = py::strip(&rest).to_owned();
        if py::length(text) <= 60 && (LEAD.is_match(text) || py::length(&rest) <= 30) {
            rest.clear(); // the whole line is the pointer, its slug included
        }
        return Some(Pointer {
            direction,
            target,
            left: rest,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lines::build;
    use crate::lines::tests::{profile, run};

    fn printed(x: f64, y: f64, text: &str, w: f64) -> Line {
        build(&[run(x, y, text, w)], &profile(), 170.0, &[]).remove(0)
    }

    #[test]
    fn labels_are_made_comparable() {
        assert_eq!(label("Page A4"), "A4");
        assert_eq!(label("P4"), "4");
        assert_eq!(label("following page"), "next");
        assert_eq!(label("preceding page"), "prev");
        assert_eq!(label("one"), "A1");
    }

    #[test]
    fn a_section_letter_beside_a_bare_number_labels_the_page() {
        let first = printed(
            0.0,
            0.0,
            "4 The Daily | Section C | Sunday, May 3, 2026",
            300.0,
        );
        let from = printed(0.0, 20.0, "from Page C1", 90.0);
        let found = folio(&[&first, &from], 600.0, &profile());
        assert_eq!(found.0.as_deref(), Some("C4"));
    }

    #[test]
    fn a_page_number_printed_with_a_zero_is_the_plain_number() {
        let line = printed(560.0, 0.0, "03", 30.0);
        assert_eq!(folio(&[&line], 600.0, &profile()).0.as_deref(), Some("3"));
    }

    #[test]
    fn a_section_is_named_by_its_code_or_its_name() {
        let prof = Profile::parse(
            "sections = 'gardens|arts'\n[section_codes]\nZZ = 'PUZZLES'\n",
            "test",
        )
        .unwrap();
        assert_eq!(section_name("Gardens |", &prof).as_deref(), Some("GARDENS"));
        assert_eq!(section_name("Arts ZZ 4", &prof).as_deref(), Some("PUZZLES"));
        assert_eq!(section_name("Money", &prof), None);
    }

    /// Pages `1..` with these labels; those listed have a story.
    fn labelled(labels: &[&str], stories: &[i64]) -> BTreeMap<i64, PageResult> {
        labels
            .iter()
            .zip(1..)
            .map(|(label, num)| {
                let mut page = PageResult::empty(num);
                page.folio = Some((*label).to_owned()).filter(|l| !l.is_empty());
                if stories.contains(&num) {
                    page.articles.push(Default::default());
                }
                (num, page)
            })
            .collect()
    }

    fn settled(labels: &[&str], stories: &[i64]) -> Vec<String> {
        let mut pages = labelled(labels, stories);
        settle(&mut pages);
        pages.values().map(|p| folio_of(p).to_owned()).collect()
    }

    #[test]
    fn a_missing_label_is_counted_from_a_neighbour() {
        // the front of part B prints nothing, or a bare number from its index: the page behind it tells
        assert_eq!(
            settled(&["", "A2", "", "7", "B2", ""], &[]),
            ["A1", "A2", "A3", "B1", "B2", "B3"]
        );
        assert_eq!(settled(&["", "", ""], &[]), ["1", "2", "3"]);
    }

    #[test]
    fn the_front_of_an_unlettered_paper_is_its_first_page_with_stories() {
        assert_eq!(settled(&["", "", "", "3"], &[2, 3, 4]), ["", "1", "2", "3"]);
        // a read label of 1 means the pages before it are not a wrapper round it
        assert_eq!(settled(&["", "1"], &[1]), ["1", "1"]);
    }

    #[test]
    fn a_label_names_the_next_page_so_labelled() {
        let pages = labelled(&["1", "4", "3", "4"], &[]);
        assert_eq!(page_of(&pages, "4", 1), Some(2));
        assert_eq!(page_of(&pages, "4", 2), Some(4));
        assert_eq!(page_of(&pages, "4", 4), Some(4));
        assert_eq!(page_of(&pages, "9", 1), None);
        assert_eq!(page_of(&pages, "next", 2), Some(3));
        assert_eq!(page_of(&pages, "prev", 2), Some(1));
        assert_eq!(part_letters("B12"), "B");
        assert_eq!(part_letters("12B"), "B");
        assert_eq!(part_letters("12"), "");
    }

    #[test]
    fn a_pointer_is_cut_from_the_text_it_closes() {
        let prof = profile();
        let found = find("See COUNCIL on page A4", &prof).unwrap();
        assert_eq!(
            (found.direction, found.target.as_str(), found.left.as_str()),
            (Direction::Out, "A4", "")
        );
        let found = find(
            "the members said they would meet again in May. Continued on page A4",
            &prof,
        )
        .unwrap();
        assert_eq!(found.left, "the members said they would meet again in May.");
        assert_eq!(
            find("From Page B1", &prof).unwrap().direction,
            Direction::In
        );
        assert_eq!(find("a line of the story", &prof), None);
    }
}
