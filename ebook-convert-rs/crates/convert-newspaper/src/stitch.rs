//! The parts of a story on different pages, joined: a story laid across two facing pages, then every "continued"
//! pointer followed, best evidence first. A pointer that cannot be followed to a part becomes a link to the
//! likeliest story on the page it names.
//!
//! Articles are named by their place in one list. A part taken into a story stays there until the end, as it can
//! still be where a pointer leads.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

use crate::jumps::page_of;
use crate::lines::join;
use crate::page::{Article, PageResult};
use crate::pattern::Pattern;
use crate::py;

/// An article of the issue: one a page holds, with the parts joined to it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct IssueArticle {
    /// The story: its first part, with the text and pictures of the others.
    pub article: Article,
    /// Whether a later part was appended.
    pub joined: bool,
    /// The pointer at the end of the last part appended.
    pub tail_continues: Option<String>,
    /// The story a pointer that could not be joined leads to: its place in the list of articles.
    pub link: Option<usize>,
    /// The page articles it is made of, as `(page number, place in that page's list)`.
    pub parts: Vec<(i64, usize)>,
}

fn constant(source: &str) -> Pattern {
    Pattern::new(source).expect("a constant pattern compiles")
}

/// What ends a sentence.
static STOP: LazyLock<Pattern> = LazyLock::new(|| constant(r"[.!?:”\x22’')\]■◆●…]$"));
/// A capitalised word that does not open a sentence.
static NAME: LazyLock<Pattern> = LazyLock::new(|| constant(r"(?<![.!?:]\s)(?<=\s)[A-Z][a-z]{3,}"));

fn words(list: &'static str) -> HashSet<&'static str> {
    list.split_ascii_whitespace().collect()
}

/// Words of pointer lines and everyday words: none of them says which story a continuation belongs to.
static GENERIC: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    words(
        "continued continues from page turn please see the and for with that this have has had was were are will \
         would could their there they them its his her she you your our who what when where why how not but can \
         been being into over under after before about also more than then some such only other said says new one \
         two",
    )
});
/// Days and months, cut to five letters.
static CALENDAR: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    words(
        "janua febru march april june july augus septe octob novem decem monda tuesd wedne thurs frida satur sunda",
    )
});

/// Words cut to five letters, so that "election" meets "elections" and "electoral".
fn stems(text: &str, least: usize) -> HashSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_ascii_lowercase())
        .filter(|w| w.len() >= least && !GENERIC.contains(w))
        .map(|w| w[..w.len().min(5)].to_owned())
        .collect()
}

/// The first eight paragraphs as one text.
fn opening(a: &Article) -> String {
    a.paragraphs
        .iter()
        .take(8)
        .map(|p| p.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Capitalised words that do not open a sentence, days and months apart: people, places, firms.
fn names(a: &Article) -> HashSet<String> {
    let text = format!(" {}", opening(a));
    NAME.find_all(&text)
        .into_iter()
        .map(|w| w[..w.len().min(5)].to_ascii_lowercase())
        .filter(|w| !GENERIC.contains(w.as_str()) && !CALENDAR.contains(w.as_str()))
        .collect()
}

/// Whether the text stops mid-sentence.
fn open_end(a: &Article) -> bool {
    a.paragraphs.last().is_some_and(|p| !STOP.is_match(&p.text))
}

/// The pointer, when there is one and it says something.
fn pointer(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|v| !v.is_empty())
}

/// The later part `t` becomes the end of the story `a`.
fn append(a: &mut IssueArticle, t: &IssueArticle) {
    let story = &mut a.article;
    let part = &t.article;
    let mut offset = story.paragraphs.len();
    let mut rest = part.paragraphs.as_slice();
    if open_end(story) {
        if let (Some(last), Some((first, others))) =
            (story.paragraphs.last_mut(), rest.split_first())
        {
            last.text = join(&last.text, &first.text);
            rest = others;
            offset -= 1;
        }
    }
    story.paragraphs.extend_from_slice(rest);
    story.images.extend(part.images.iter().map(|image| {
        let mut image = image.clone();
        image.after_paragraph += offset;
        image
    }));
    a.parts.extend_from_slice(&t.parts);
    if story.byline.is_empty() {
        story.byline.clone_from(&part.byline);
    }
    if pointer(&story.continued_from).is_none() {
        story.continued_from.clone_from(&part.continued_from);
    }
    a.joined = true;
    a.tail_continues.clone_from(&part.continues_to);
}

/// Appends the article at `part` to the one at `story`.
fn take_in(articles: &mut [IssueArticle], story: usize, part: usize) {
    let t = articles[part].clone();
    append(&mut articles[story], &t);
}

/// The articles not marked as gone, in order.
fn without(articles: Vec<IssueArticle>, gone: &[bool]) -> Vec<IssueArticle> {
    articles
        .into_iter()
        .zip(gone)
        .filter_map(|(a, &gone)| (!gone).then_some(a))
        .collect()
}

/// A story laid across two facing pages goes on with no pointer: the right-hand page has its later columns with no
/// headline. Joins them only where the sentence itself runs over, and only one story and one part can be meant.
pub fn spreads(mut articles: Vec<IssueArticle>) -> Vec<IssueArticle> {
    let mut on: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (i, a) in articles.iter().enumerate() {
        on.entry(a.article.page).or_default().push(i);
    }
    let mut taken = vec![false; articles.len()];
    for (&left, stories) in on.iter().filter(|(page, _)| *page % 2 == 0) {
        let Some(facing) = on.get(&(left + 1)) else {
            continue;
        };
        let mut parts = facing.iter().copied().filter(|&i| {
            let t = &articles[i].article;
            t.headline.is_empty()
                && t.label.is_empty()
                && pointer(&t.continued_from).is_none()
                && t.paragraphs
                    .first()
                    .is_some_and(|p| py::starts_lower(&p.text))
                && py::length(&t.text()) >= 600
        });
        let (Some(t), None) = (parts.next(), parts.next()) else {
            continue;
        };
        let part = &articles[t].article;
        let mut found = stories.iter().copied().filter(|&i| {
            let a = &articles[i].article;
            !a.headline.is_empty()
                && a.digest.is_empty()
                && pointer(&a.continues_to).is_none()
                && open_end(a)
                && py::length(&a.text()) >= 1000
                && a.face == part.face
                && a.section == part.section
        });
        if let (Some(story), None) = (found.next(), found.next()) {
            take_in(&mut articles, story, t);
            taken[t] = true;
        }
    }
    without(articles, &taken)
}

/// What two pieces of an issue's text say about belonging together. Only words few stories use can tell.
struct Evidence {
    /// Stems of each article's headline and text, as they were before any part was joined.
    body: Vec<HashSet<String>>,
    /// Stems of its title words.
    head: Vec<HashSet<String>>,
    /// Stems too many stories use to tell them apart.
    common: HashSet<String>,
}

/// What [`Evidence::weigh`] finds.
struct Weight {
    weight: usize,
    /// Is there any evidence at all?
    shown: bool,
    /// Do the title words name it?
    named: bool,
}

impl Evidence {
    fn new(articles: &[IssueArticle]) -> Self {
        let body: Vec<HashSet<String>> = articles
            .iter()
            .map(|a| {
                let mut said = vec![a.article.headline.as_str()];
                said.extend(a.article.paragraphs.iter().map(|p| p.text.as_str()));
                stems(&said.join(" "), 4)
            })
            .collect();
        let head = articles
            .iter()
            .map(|a| {
                let a = &a.article;
                let mut said = vec![a.headline.as_str(), a.slug.as_str(), a.label.as_str()];
                said.extend(a.deck.iter().map(String::as_str));
                stems(&said.join(" "), 3)
            })
            .collect();
        let mut used: HashMap<&String, usize> = HashMap::new();
        for word in body.iter().flatten() {
            *used.entry(word).or_default() += 1;
        }
        let most = py::max(2.0, 0.08 * articles.len() as f64);
        let common = used
            .into_iter()
            .filter(|&(_, n)| n as f64 > most)
            .map(|(word, _)| word.clone())
            .collect();
        Evidence { body, head, common }
    }

    /// `a`: the story, `t`: the later part.
    fn weigh(&self, articles: &[IssueArticle], a: usize, t: usize) -> Weight {
        let rare = |w: &&String| !self.common.contains(*w);
        let named: HashSet<&String> = self.head[a]
            .intersection(&self.head[t])
            .filter(rare)
            .collect();
        // a keyword found in the story's text
        let called = self.head[t]
            .intersection(&self.body[a])
            .filter(|w| rare(w) && !named.contains(w))
            .count();
        let part = &articles[t].article;
        let opens = stems(&format!("{} {}", opening(part), part.headline), 4);
        let shared = self.body[a].intersection(&opens).filter(rare).count();
        Weight {
            weight: 5 * named.len() + 2 * called.min(3) + shared.min(10),
            shown: !named.is_empty() || called > 0 || shared >= 2,
            named: !named.is_empty() || called > 0,
        }
    }

    /// Names in common, the issue's everyday ones too: two or more still choose between the stories of one page.
    fn overlap(articles: &[IssueArticle], a: usize, t: usize) -> usize {
        names(&articles[a].article)
            .intersection(&names(&articles[t].article))
            .count()
    }
}

/// Every `(story, later part)` that could be a jump, given the pages the two name, best first.
fn pairs(
    articles: &[IssueArticle],
    sources: &[usize],
    tails: &[usize],
    pages: &BTreeMap<i64, PageResult>,
    evidence: &Evidence,
) -> Vec<(usize, usize)> {
    let target: Vec<Option<i64>> = sources
        .iter()
        .map(|&a| {
            let a = &articles[a].article;
            pointer(&a.continues_to).and_then(|want| page_of(pages, want, a.page))
        })
        .collect();
    let mut wanted: HashMap<i64, usize> = HashMap::new();
    for &page in target.iter().flatten() {
        *wanted.entry(page).or_default() += 1;
    }
    let mut offered: HashMap<i64, usize> = HashMap::new();
    for &t in tails {
        let t = &articles[t].article;
        if pointer(&t.continued_from).is_some() {
            *offered.entry(t.page).or_default() += 1;
        }
    }
    // where each part says it comes from
    let back: Vec<Option<i64>> = tails
        .iter()
        .map(|&t| {
            let t = &articles[t].article;
            pointer(&t.continued_from).and_then(|want| page_of(pages, want, t.page))
        })
        .collect();
    let mut found: Vec<(usize, usize, usize)> = Vec::new();
    for (i, &a) in sources.iter().enumerate() {
        let page = articles[a].article.page;
        for (j, &t) in tails.iter().enumerate() {
            let part = &articles[t].article;
            if t == a || part.page <= page {
                continue;
            }
            let on_target = target[i] == Some(part.page);
            let points_back = back[j] == Some(page);
            if !(on_target || points_back) {
                continue;
            }
            let weighed = evidence.weigh(articles, a, t);
            // without words in common, only the one story pointing to a page and the one part there pointing back
            let sole = on_target
                && points_back
                && wanted.get(&part.page) == Some(&1)
                && offered.get(&part.page) == Some(&1);
            // a part that names no page back is known only by the words of its title
            if !(weighed.shown || sole)
                || (pointer(&part.continued_from).is_none() && !weighed.named)
            {
                continue;
            }
            let score = weighed.weight
                + 3 * usize::from(points_back)
                + 4 * usize::from(on_target)
                + 2 * usize::from(open_end(&articles[a].article));
            found.push((score, i, j));
        }
    }
    found.sort_by(|x, y| y.0.cmp(&x.0).then((x.1, x.2).cmp(&(y.1, y.2))));
    found
        .into_iter()
        .map(|(_, i, j)| (sources[i], tails[j]))
        .collect()
}

/// Joins "continued from" parts onto the stories that point to them, best evidence first and through every hop;
/// links what cannot be joined, where the words say to which story. A link is given as a place in the list
/// returned.
pub fn stitch(
    mut articles: Vec<IssueArticle>,
    pages: &BTreeMap<i64, PageResult>,
) -> Vec<IssueArticle> {
    let evidence = Evidence::new(&articles);
    let count = articles.len();
    let all = || articles.iter().map(|a| &a.article).enumerate();
    // a digest item points at a story
    let sources: Vec<usize> = all()
        .filter(|(_, a)| pointer(&a.continues_to).is_some() && a.digest.is_empty())
        .map(|(i, _)| i)
        .collect();
    // a part is known by its "continued from" line, or by a small title of its own on a page a story points to
    let tails: Vec<usize> = all()
        .filter(|(_, a)| {
            pointer(&a.continued_from).is_some()
                || (!a.label.is_empty() && !a.paragraphs.is_empty())
        })
        .map(|(i, _)| i)
        .collect();
    let mut after: Vec<Option<usize>> = vec![None; count];
    let mut before: Vec<Option<usize>> = vec![None; count];
    for (a, t) in pairs(&articles, &sources, &tails, pages, &evidence) {
        if after[a].is_none() && before[t].is_none() {
            after[a] = Some(t);
            before[t] = Some(a);
        }
    }
    // parts that say where they come from, when the story's own pointer was not read
    let mut on: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, a) in articles.iter().enumerate() {
        on.entry(a.article.page).or_default().push(i);
    }
    for &t in &tails {
        let part = &articles[t].article;
        let Some(want) = pointer(&part.continued_from).filter(|_| before[t].is_none()) else {
            continue;
        };
        let Some(source) = page_of(pages, want, part.page).filter(|&n| n < part.page) else {
            continue;
        };
        let mut best: Option<(usize, usize)> = None;
        for &a in on.get(&source).into_iter().flatten() {
            let story = &articles[a].article;
            if a == t
                || !story.digest.is_empty()
                || after[a].is_some()
                || pointer(&story.continues_to).is_some()
                || !open_end(story)
            {
                continue;
            }
            let weighed = evidence.weigh(&articles, a, t);
            if weighed.named && best.is_none_or(|(most, _)| weighed.weight > most) {
                best = Some((weighed.weight, a));
            }
        }
        if let Some((_, a)) = best {
            after[a] = Some(t);
            before[t] = Some(a);
        }
    }
    // every part leads to a later page, so no chain closes on itself
    let mut owner: Vec<usize> = (0..count).collect();
    for a in 0..count {
        if before[a].is_some() {
            continue;
        }
        let mut next = after[a];
        while let Some(part) = next {
            take_in(&mut articles, a, part);
            owner[part] = a;
            next = after[part];
        }
    }
    // pointers that could not be joined become links to the likeliest story on the page they name
    for a in 0..count {
        if before[a].is_some() || articles[a].joined {
            continue;
        }
        let story = &articles[a].article;
        let wants = [&story.continues_to, &story.continued_from];
        let mut link = None;
        for want in wants.into_iter().filter_map(pointer) {
            let Some(target) = page_of(pages, want, story.page) else {
                continue;
            };
            let mut best: Option<((usize, usize), usize)> = None;
            for &t in on.get(&target).into_iter().flatten() {
                // a part already joined to its story is spoken for: nothing else points forward to it
                if !articles[t].article.digest.is_empty()
                    || owner[t] == a
                    || (pointer(&story.continues_to) == Some(want) && before[t].is_some())
                {
                    continue;
                }
                let weighed = if pointer(&story.continued_from) == Some(want) {
                    evidence.weigh(&articles, t, a)
                } else {
                    evidence.weigh(&articles, a, t)
                };
                // a digest item is a sentence or two: one word in common can be chance
                let digest = !story.digest.is_empty();
                let shown = weighed.shown && !(digest && weighed.weight < 2);
                let common = Evidence::overlap(&articles, a, t);
                let rank = (if shown { weighed.weight } else { 0 }, common);
                // an item of a digest names few people or places: one in common will do
                if (shown || common >= if digest { 1 } else { 2 })
                    && best.is_none_or(|(most, _)| rank > most)
                {
                    best = Some((rank, owner[t]));
                }
            }
            if let Some((_, found)) = best {
                link = Some(found);
                break;
            }
        }
        articles[a].link = link;
    }
    // places in the list once the parts are gone
    let gone: Vec<bool> = before.iter().map(Option::is_some).collect();
    let places: Vec<usize> = gone
        .iter()
        .scan(0, |kept, &gone| {
            let place = *kept;
            *kept += usize::from(!gone);
            Some(place)
        })
        .collect();
    for a in &mut articles {
        a.link = a.link.map(|i| places[i]);
    }
    without(articles, &gone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Image, Paragraph};

    fn article(page: i64, headline: &str, text: &[&str]) -> IssueArticle {
        IssueArticle {
            article: Article {
                page,
                headline: headline.into(),
                paragraphs: text
                    .iter()
                    .map(|t| Paragraph {
                        text: (*t).into(),
                        sub: false,
                    })
                    .collect(),
                ..Article::default()
            },
            parts: vec![(page, 0)],
            ..IssueArticle::default()
        }
    }

    /// Pages whose labels are their numbers.
    fn pages(numbers: &[i64]) -> BTreeMap<i64, PageResult> {
        numbers
            .iter()
            .map(|&n| {
                let mut page = PageResult::empty(n);
                page.folio = Some(n.to_string());
                (n, page)
            })
            .collect()
    }

    fn said(a: &IssueArticle) -> String {
        a.article.text()
    }

    #[test]
    fn words_are_cut_to_stems_and_names_found() {
        assert_eq!(
            stems("The elections, electoral! and A-to-Z said", 4),
            ["elect".to_owned()].into()
        );
        assert_eq!(
            stems("tax cut", 3),
            ["tax".to_owned(), "cut".to_owned()].into()
        );
        let a = article(
            1,
            "",
            &["Then Harbour folk met Quimby on Monday. Later they left."],
        )
        .article;
        assert_eq!(names(&a), ["harbo".to_owned(), "quimb".to_owned()].into());
        assert!(open_end(&article(1, "", &["and then the"]).article));
        assert!(!open_end(&article(1, "", &["done.\""]).article));
        assert!(!open_end(&article(1, "", &[]).article));
    }

    #[test]
    fn a_continued_story_is_joined_through_every_hop() {
        let mut first = article(1, "Harbour plan", &["The harbour dredging was put to the"]);
        first.article.continues_to = Some("3".into());
        first.article.images.push(Image {
            rect: [0.0; 4],
            caption: String::new(),
            credit: String::new(),
            after_paragraph: 1,
            page: 1,
        });
        let other = article(1, "Orchard fair", &["Apples were shown."]);
        let mut second = article(3, "", &["vote on the harbour dredging,", "and the"]);
        second.article.label = "HARBOUR".into();
        second.article.continued_from = Some("1".into());
        second.article.continues_to = Some("5".into());
        second.article.byline = "By Pat Doe".into();
        second.article.images = first.article.images.clone();
        second.parts = vec![(3, 0)];
        let mut third = article(5, "", &["harbour dredging goes on."]);
        third.article.continued_from = Some("3".into());
        third.parts = vec![(5, 0)];
        let found = stitch(vec![first, other, second, third], &pages(&[1, 3, 5]));
        assert_eq!(found.len(), 2);
        let story = &found[0];
        assert!(story.joined);
        assert_eq!(
            said(story),
            "The harbour dredging was put to the vote on the harbour dredging, and the harbour dredging goes on."
        );
        assert_eq!(story.article.byline, "By Pat Doe");
        assert_eq!(story.article.continued_from.as_deref(), Some("1"));
        assert_eq!(story.tail_continues, None);
        assert_eq!(story.parts, [(1, 0), (3, 0), (5, 0)]);
        let after: Vec<usize> = story
            .article
            .images
            .iter()
            .map(|i| i.after_paragraph)
            .collect();
        assert_eq!(after, [1, 1]);
        assert!(!found[1].joined);
    }

    #[test]
    fn a_part_that_names_its_page_finds_a_story_whose_pointer_was_not_read() {
        let story = article(1, "Harbour plan", &["The dredging was put to the"]);
        let mut part = article(2, "", &["harbour board on Friday."]);
        part.article.label = "HARBOUR".into();
        part.article.continued_from = Some("1".into());
        let found = stitch(vec![story, part], &pages(&[1, 2]));
        assert_eq!(found.len(), 1);
        assert!(found[0].joined);
    }

    #[test]
    fn a_pointer_that_cannot_be_joined_links_to_the_story_it_names() {
        let mut item = article(1, "Dredging", &["The harbour dredging was approved."]);
        item.article.digest = "Briefly".into();
        item.article.continues_to = Some("3".into());
        let part = article(2, "", &[]);
        let fair = article(3, "Orchard fair", &["Apples were shown."]);
        let story = article(3, "Harbour dredging", &["The harbour will be dredged."]);
        let found = stitch(vec![item, part, fair, story], &pages(&[1, 2, 3]));
        assert_eq!(found.len(), 4);
        assert_eq!(found[0].link, Some(3));
        assert_eq!(found[3].link, None);
        assert!(!found[0].joined);
    }

    #[test]
    fn a_link_counts_places_after_the_parts_are_gone() {
        let mut first = article(1, "Harbour plan", &["The harbour dredging was put to the"]);
        first.article.continues_to = Some("2".into());
        let mut part = article(2, "", &["harbour board."]);
        part.article.continued_from = Some("1".into());
        let mut item = article(2, "Orchard", &["The orchard fair."]);
        item.article.digest = "Briefly".into();
        item.article.continues_to = Some("3".into());
        let fair = article(3, "Orchard fair", &["The orchard apples were shown."]);
        let found = stitch(vec![first, part, item, fair], &pages(&[1, 2, 3]));
        assert_eq!(found.len(), 3);
        assert_eq!(found[1].link, Some(2));
    }

    #[test]
    fn a_story_across_two_facing_pages_is_joined() {
        let long = "made up words ".repeat(80);
        let story = article(2, "Harbour plan", &[long.trim_end()]);
        let part = article(3, "", &[long.trim_end()]);
        let found = spreads(vec![story.clone(), part.clone()]);
        assert_eq!(found.len(), 1);
        assert!(found[0].joined);
        // two stories it could end, so neither
        assert_eq!(
            spreads(vec![story.clone(), story.clone(), part.clone()]).len(),
            3
        );
        // pages that do not face each other
        let mut apart = part;
        apart.article.page = 4;
        assert_eq!(spreads(vec![story, apart]).len(), 2);
    }
}
