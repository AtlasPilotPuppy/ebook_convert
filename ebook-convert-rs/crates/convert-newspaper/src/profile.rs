//! A publication profile (`newspaper/profiles/<name>.toml`): everything paper-specific the parser knows.
//!
//! The profiles are the files the Python parser reads. Those present at build time are part of the binary; a
//! path, or a folder named by `NEWS_PROFILES`, overrides them.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use serde::Deserialize;

use crate::pattern::Pattern;
use crate::{Error, Result};

/// `(name, text)` of the profiles built in.
const EMBEDDED: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/profiles.rs"));

const NEVER: &str = r"(?!)";
/// Used when a profile says nothing: the common English wordings.
const JUMP_OUT: &str = concat!(
    r"(?i)(?:\bsee\b.{0,40}?\bon\s+page|\bcontinued\s+on(?:\s+page)?|\b(?:please\s+)?turn\s+to(?:\s+page)?)",
    r"\s+([A-Z]{0,2}\d+[A-Z]{0,2}|following page|next page)"
);
const JUMP_IN: &str =
    r"(?i)\b(?:continued\s+)?from\s+(?:page\s+([A-Z]{0,2}\d+[A-Z]{0,2})|preceding page)";
/// The page label that closes an item in a digest column: "... end of the item. B2".
const BRIEF_REF: &str =
    "(?<=[.?!\u{201d}\"\u{2019})])\\s*(?:\\(?(?:Page\\s+|P)\\s?)?\\b([A-Z]{1,2}\\d{1,3})\\)?$";

/// A typeface and the sizes, in parser units, it has one meaning in.
#[derive(Debug, Clone)]
pub struct Face {
    /// Searched for in the family name.
    pub family: Pattern,
    /// Smallest size.
    pub smallest: f64,
    /// Largest size.
    pub largest: f64,
}

impl Face {
    /// Whether text of this family and size is of this face.
    pub fn matches(&self, family: &str, size: f64) -> bool {
        self.family.is_match(family) && self.smallest <= size && size <= self.largest
    }
}

/// A profile with its patterns compiled.
#[derive(Debug, Clone)]
pub struct Profile {
    /// The file name without `.toml`.
    pub name: String,
    /// Families of running text.
    pub body: Pattern,
    /// Smallest and largest size of running text.
    pub body_sizes: (f64, f64),
    /// Families of headlines.
    pub head: Pattern,
    /// Smallest headline size.
    pub head_min: f64,
    /// Families whose text is left out.
    pub drop: Pattern,
    /// "Continued on page N"; its group is the page.
    pub jump_out: Pattern,
    /// "Continued from page N"; its group is the page.
    pub jump_in: Pattern,
    /// Section names at the top of a page.
    pub sections: Pattern,
    /// The same, searched for without regard to case.
    pub sections_ignoring_case: Pattern,
    /// The same, matching a whole line without regard to case.
    pub sections_whole: Pattern,
    /// Page label prefixes that name a section, in the file's order.
    pub section_codes: IndexMap<String, String>,
    /// Faces of captions.
    pub caption_faces: Vec<Face>,
    /// The face of picture credits.
    pub credit_face: Option<Face>,
    /// Headlines of what is not a story.
    pub skip_head: Pattern,
    /// Families of pull quotes.
    pub pullquote: Pattern,
    /// Boxes that only advertise another page.
    pub teaser: Pattern,
    /// What a byline reads like.
    pub byline: Option<Pattern>,
    /// Faces of bylines.
    pub byline_faces: Vec<Face>,
    /// Faces of decks.
    pub deck_faces: Vec<Face>,
    /// Faces of the small titles that open a continuation.
    pub jump_heads: Vec<Face>,
    /// The page label that closes an item of a digest column.
    pub brief_ref: Pattern,
    /// Further story faces learnt from an issue (see [`crate::faces`]); none as a file is read.
    pub second_faces: Vec<String>,
    /// Sizes outside `body_sizes` at which those faces set stories.
    pub second_sizes: BTreeMap<String, BTreeSet<i64>>,
}

/// Whether one of the faces takes this family at this size.
fn any_face<'a>(faces: impl IntoIterator<Item = &'a Face>, family: &str, size: i64) -> bool {
    faces.into_iter().any(|f| f.matches(family, size as f64))
}

type RawFace = (String, f64, f64);

/// The file as written; what it leaves out has the Python parser's defaults.
#[derive(Deserialize)]
#[serde(default)]
struct Raw {
    body: String,
    body_sizes: (f64, f64),
    head: String,
    head_min: f64,
    drop: String,
    jump_out: String,
    jump_in: String,
    sections: String,
    section_codes: IndexMap<String, String>,
    caption_faces: Vec<RawFace>,
    caption_credit: Option<RawFace>,
    skip_head: String,
    pullquote: String,
    teaser: String,
    byline: Option<String>,
    byline_faces: Vec<RawFace>,
    deck_faces: Vec<RawFace>,
    jump_heads: Vec<RawFace>,
    brief_ref: String,
}

impl Default for Raw {
    fn default() -> Self {
        Raw {
            body: NEVER.into(),
            body_sizes: (11.0, 15.0),
            head: NEVER.into(),
            head_min: 20.0,
            drop: NEVER.into(),
            jump_out: JUMP_OUT.into(),
            jump_in: JUMP_IN.into(),
            sections: NEVER.into(),
            section_codes: IndexMap::new(),
            caption_faces: Vec::new(),
            caption_credit: None,
            skip_head: NEVER.into(),
            pullquote: NEVER.into(),
            teaser: NEVER.into(),
            byline: None,
            byline_faces: Vec::new(),
            deck_faces: Vec::new(),
            jump_heads: Vec::new(),
            brief_ref: BRIEF_REF.into(),
        }
    }
}

fn faces(raw: Vec<RawFace>) -> Result<Vec<Face>> {
    raw.into_iter().map(face).collect()
}

fn face((family, smallest, largest): RawFace) -> Result<Face> {
    Ok(Face {
        family: Pattern::new(&family)?,
        smallest,
        largest,
    })
}

impl Profile {
    /// Reads the text of a profile file and compiles its patterns.
    pub fn parse(text: &str, name: &str) -> Result<Self> {
        let invalid = |reason: String| Error::Profile {
            name: name.to_owned(),
            reason,
        };
        let mut table: toml::Table = toml::from_str(text).map_err(|e| invalid(e.to_string()))?;
        // an empty value means the default
        table.retain(|_, value| value.as_str() != Some(""));
        let raw: Raw = toml::Value::Table(table)
            .try_into()
            .map_err(|e: toml::de::Error| invalid(e.to_string()))?;
        Ok(Profile {
            name: name.to_owned(),
            body: Pattern::new(&raw.body)?,
            body_sizes: raw.body_sizes,
            head: Pattern::new(&raw.head)?,
            head_min: raw.head_min,
            drop: Pattern::new(&raw.drop)?,
            jump_out: Pattern::new(&raw.jump_out)?,
            jump_in: Pattern::new(&raw.jump_in)?,
            sections: Pattern::new(&raw.sections)?,
            sections_ignoring_case: Pattern::ignoring_case(&raw.sections)?,
            sections_whole: Pattern::ignoring_case(&format!(r"\A(?:{})\Z", raw.sections))?,
            section_codes: raw.section_codes,
            caption_faces: faces(raw.caption_faces)?,
            credit_face: raw.caption_credit.map(face).transpose()?,
            skip_head: Pattern::new(&raw.skip_head)?,
            pullquote: Pattern::new(&raw.pullquote)?,
            teaser: Pattern::new(&raw.teaser)?,
            byline: raw.byline.as_deref().map(Pattern::new).transpose()?,
            byline_faces: faces(raw.byline_faces)?,
            deck_faces: faces(raw.deck_faces)?,
            jump_heads: faces(raw.jump_heads)?,
            brief_ref: Pattern::new(&raw.brief_ref)?,
            second_faces: Vec::new(),
            second_sizes: BTreeMap::new(),
        })
    }

    /// Whether this is a face of captions.
    pub fn is_caption_face(&self, family: &str, size: i64) -> bool {
        any_face(&self.caption_faces, family, size)
    }

    /// Whether this is the face of picture credits.
    pub fn is_credit_face(&self, family: &str, size: i64) -> bool {
        any_face(&self.credit_face, family, size)
    }

    /// Whether this is a face of bylines.
    pub fn is_byline_face(&self, family: &str, size: i64) -> bool {
        any_face(&self.byline_faces, family, size)
    }

    /// Whether this is a face of decks.
    pub fn is_deck_face(&self, family: &str, size: i64) -> bool {
        any_face(&self.deck_faces, family, size)
    }

    /// Whether this is a face of the small titles that open a continuation.
    pub fn is_jump_head_face(&self, family: &str, size: i64) -> bool {
        any_face(&self.jump_heads, family, size)
    }

    /// A profile by name, or by the path of a `.toml` file. A name is looked for in the folder `NEWS_PROFILES`
    /// names, then among those built in.
    pub fn load(spec: &str) -> Result<Self> {
        let folder = std::env::var_os("NEWS_PROFILES")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from);
        Self::load_from(spec, folder.as_deref())
    }

    fn load_from(spec: &str, folder: Option<&Path>) -> Result<Self> {
        let path = Path::new(spec);
        if path.extension().is_some_and(|e| e == "toml") && path.is_file() {
            return Self::read(path);
        }
        let is_name = !spec.is_empty()
            && spec
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if is_name {
            if let Some(found) = folder.map(|f| f.join(format!("{spec}.toml"))) {
                if found.is_file() {
                    return Self::read(&found);
                }
            }
            if let Some((name, text)) = EMBEDDED.iter().find(|(name, _)| *name == spec) {
                return Self::parse(text, name);
            }
        }
        Err(Error::Profile {
            name: spec.to_owned(),
            reason: format!("no such profile (built in: {})", names().join(", ")),
        })
    }

    fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|e| Error::io("read", path, e))?;
        let name = path.file_stem().unwrap_or_default().to_string_lossy();
        Self::parse(&text, &name)
    }
}

/// The names of the profiles built in.
pub fn names() -> Vec<&'static str> {
    EMBEDDED.iter().map(|(name, _)| *name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_built_in_profile_compiles() {
        assert!(!names().is_empty());
        for name in names() {
            let profile = Profile::load_from(name, None).unwrap();
            assert_eq!(profile.name, name);
        }
    }

    #[test]
    fn a_missing_or_empty_value_has_the_default() {
        let profile = Profile::parse("body = 'Text'\nhead = ''\nbyline = ''\n", "made").unwrap();
        assert!(profile.body.is_match("Text"));
        assert!(!profile.head.is_match("anything"));
        assert!(profile.byline.is_none());
        assert_eq!((profile.body_sizes, profile.head_min), ((11.0, 15.0), 20.0));
        assert!(profile.jump_out.is_match("Please turn to page A4"));
        assert!(profile.jump_in.is_match("Continued from page 2"));
        let end = profile
            .brief_ref
            .captures("A made up end. (Page B2)")
            .unwrap();
        assert_eq!(&end[1], "B2");
    }

    #[test]
    fn section_codes_keep_the_order_written() {
        let profile = Profile::parse("[section_codes]\nZZ = 'z'\nAA = 'a'\n", "made").unwrap();
        assert_eq!(
            profile.section_codes.keys().collect::<Vec<_>>(),
            ["ZZ", "AA"]
        );
    }

    #[test]
    fn a_folder_and_a_path_override_what_is_built_in() {
        let dir = tempfile::tempdir().unwrap();
        let name = names()[0];
        let path = dir.path().join(format!("{name}.toml"));
        std::fs::write(&path, "head_min = 99\n").unwrap();
        let found = Profile::load_from(name, Some(dir.path())).unwrap();
        assert_eq!(found.head_min, 99.0);
        let found = Profile::load_from(path.to_str().unwrap(), None).unwrap();
        assert_eq!(found.head_min, 99.0);
        assert!(Profile::load_from("no-such-paper", Some(dir.path())).is_err());
        assert!(Profile::load_from("../etc", None).is_err());
    }

    #[test]
    fn a_broken_pattern_is_an_error() {
        assert!(matches!(
            Profile::parse("body = '('", "made"),
            Err(Error::Pattern { .. })
        ));
    }
}
