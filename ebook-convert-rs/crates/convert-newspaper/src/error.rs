use std::path::PathBuf;

/// What can go wrong. No message quotes the text of a document.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A file or folder could not be read or written.
    #[error("cannot {action} {path}: {source}", path = .path.display())]
    Io {
        /// What was being done, such as `read`.
        action: &'static str,
        /// The file or folder.
        path: PathBuf,
        /// The system's error.
        source: std::io::Error,
    },
    /// A poppler tool could not be run, failed, took too long or said too much.
    #[error("{tool}: {reason}")]
    Tool {
        /// The program.
        tool: String,
        /// What happened.
        reason: String,
    },
    /// The input is not a PDF that can be read.
    #[error("not a readable PDF")]
    NotPdf,
    /// A poppler tool wrote something that cannot be understood.
    #[error("unexpected output of {tool}: {reason}")]
    Output {
        /// The program.
        tool: &'static str,
        /// What is wrong with it, without the text itself.
        reason: String,
    },
    /// The PDF's own objects or drawing instructions cannot be followed.
    #[error("cannot read the page content: {0}")]
    Content(&'static str),
    /// No profile of that name, or one that cannot be read.
    #[error("profile {name:?}: {reason}")]
    Profile {
        /// The name or path asked for.
        name: String,
        /// What is wrong.
        reason: String,
    },
    /// A regular expression of a profile does not compile.
    #[error("pattern {pattern:?}: {reason}")]
    Pattern {
        /// The pattern as the profile writes it.
        pattern: String,
        /// What is wrong.
        reason: String,
    },
    /// The book of a parsed issue cannot be made.
    #[error("cannot make the book: {reason}")]
    Book {
        /// What is wrong, without the text of the document.
        reason: String,
    },
    /// A `--pages` value that is not numbers and ranges.
    #[error("not a list of pages: {0:?}")]
    PageList(String),
}

/// The result of everything here that can fail.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn io(action: &'static str, path: &std::path::Path, source: std::io::Error) -> Self {
        Error::Io {
            action,
            path: path.to_owned(),
            source,
        }
    }
}
