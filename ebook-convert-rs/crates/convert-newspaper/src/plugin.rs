//! A newspaper PDF as the input of a conversion: parsed and laid out as a book in one step. The book is finished:
//! the transforms made for reflowed documents are not for it (they would drop the cover, split the articles and
//! give it a new identifier).

use std::path::{Path, PathBuf};

use convert_core::book::{BookDocument, EbookFormat};
use convert_core::error::{ConvertError, Result};
use convert_core::options::ConversionOptions;
use convert_core::plugin::InputPlugin;

use crate::book::{self, BookOptions};
use crate::issue;
use crate::output;
use crate::profile::Profile;

/// Reads a PDF as an issue of one publication.
#[derive(Debug, Clone)]
pub struct NewspaperInputPlugin {
    /// The publication.
    pub profile: Profile,
    /// The pages wanted, from 1; `None` or none at all means every page.
    pub pages: Option<Vec<i64>>,
    /// What the caller chooses about the book.
    pub book: BookOptions,
    /// Where to write the parse as well, if anywhere.
    pub parse_json: Option<PathBuf>,
}

impl NewspaperInputPlugin {
    fn read(&self, pdf: &Path) -> crate::Result<BookDocument> {
        let issue = issue::parse(pdf, &self.profile, self.pages.as_deref())?;
        log::info!(
            "{} pages, {} articles",
            issue.pages.len(),
            issue.articles.len()
        );
        if let Some(path) = &self.parse_json {
            output::write_json(&issue, path, self.book.ads)?;
        }
        book::build(&issue, pdf, &self.book)
    }
}

impl InputPlugin for NewspaperInputPlugin {
    fn name(&self) -> &str {
        "Newspaper PDF Input"
    }

    fn supported_formats(&self) -> &[EbookFormat] {
        &[EbookFormat::Pdf]
    }

    fn convert(&self, input_path: &Path, _options: &ConversionOptions) -> Result<BookDocument> {
        self.read(input_path)
            .map_err(|e| ConvertError::Pdf(e.to_string()))
    }
}
