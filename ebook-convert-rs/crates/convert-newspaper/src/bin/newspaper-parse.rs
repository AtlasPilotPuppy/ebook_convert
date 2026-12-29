//! The parser as the parity tools call it (`newspaper/PARITY.md`): the parse goes to `-o`, and `--dump` also writes
//! `extract.json`, `lines.json`, `groups.json` and `pages.json`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use convert_newspaper::extract::{Document, Extractor};
use convert_newspaper::profile::Profile;
use convert_newspaper::{dump, issue, output, page, parse_page_list, Result};

#[derive(Parser)]
#[command(name = "newspaper-parse", version, about = "Newspaper PDF parser")]
struct Cli {
    /// The issue
    pdf: PathBuf,

    /// A profile name, or the path of a .toml file
    #[arg(long)]
    profile: String,

    /// Page numbers from 1, commas and ranges (default: all)
    #[arg(long)]
    pages: Option<String>,

    /// Model tier; only none is implemented
    #[arg(long, default_value = "none", value_parser = ["none"])]
    model: String,

    /// Folder for the intermediate stages
    #[arg(long)]
    dump: Option<PathBuf>,

    /// Where the parse goes
    #[arg(short, long)]
    output: PathBuf,
}

fn run(cli: &Cli) -> Result<usize> {
    let profile = Profile::load(&cli.profile)?;
    let pages = cli.pages.as_deref().map(parse_page_list).transpose()?;
    let loaded = Document::open(&cli.pdf, pages.as_deref())?.load()?;
    if let Some(into) = &cli.dump {
        dump::write_extract(&loaded, into)?;
    }
    let (learnt, parsed) = page::parse_pages(&loaded, &profile)?;
    // a page asked for twice is one page from here on
    let by_number: BTreeMap<_, _> = parsed.into_iter().map(|p| (p.1.result.num, p)).collect();
    let (set, parsed): (Vec<_>, Vec<_>) = by_number.into_values().unzip();
    if let Some(into) = &cli.dump {
        dump::write_lines(&learnt, &set, into)?;
        let groups: Vec<_> = parsed
            .iter()
            .map(|p| dump::PageGroups {
                num: p.result.num,
                lines: &p.lines,
                headings: &p.headings,
                given: p.given,
                grouped: &p.grouped,
                stories: &p.stories,
            })
            .collect();
        dump::write_groups(&groups, into)?;
        let results: Vec<_> = parsed.iter().map(|p| &p.result).collect();
        dump::write_pages(&results, into)?;
    }
    let found = issue::assemble(&profile.name, parsed.into_iter().map(|p| p.result));
    output::write_json(&found, &cli.output, true)?;
    Ok(loaded.len())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli) {
        Ok(_) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("newspaper-parse: {e}");
            ExitCode::FAILURE
        }
    }
}
