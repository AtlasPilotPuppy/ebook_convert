//! ebook-convert-rs — Rust reimplementation of Calibre's ebook-convert.
//!
//! Supports two CLI modes:
//! - Legacy: `ebook-convert-rs input.pdf output.epub [--options]`
//! - Modern: `ebook-convert-rs convert --from pdf --to epub input.pdf -o output.epub`

use std::path::PathBuf;
use std::process;

use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand};

use convert_core::book::EbookFormat;
use convert_core::options::{ConversionOptions, PdfEngine};
use convert_core::pipeline::PipelineBuilder;
use convert_core::plugin::{InputPlugin, OutputPlugin, Transform};

#[derive(Parser)]
#[command(
    name = "ebook-convert-rs",
    version,
    about = "Fast ebook format converter"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Input file (legacy mode)
    #[arg(global = false)]
    input: Option<PathBuf>,

    /// Output file (legacy mode)
    #[arg(global = false)]
    output: Option<PathBuf>,

    /// Verbosity level
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,

    /// Extra CSS to apply
    #[arg(long, global = true)]
    extra_css: Option<String>,

    /// Maximum image size (WxH). Defaults to output profile screen size.
    #[arg(long, global = true)]
    max_image_size: Option<String>,

    /// JPEG quality for transcoded images (1-100, default 80)
    #[arg(long, global = true)]
    jpeg_quality: Option<u8>,

    /// Debug pipeline output directory
    #[arg(long, global = true)]
    debug_pipeline: Option<PathBuf>,

    /// PDF extraction engine: auto, image-only, text-only (default: auto)
    #[arg(long, global = true)]
    pdf_engine: Option<String>,

    /// PDF rendering DPI (default: 200)
    #[arg(long, global = true)]
    pdf_dpi: Option<u16>,

    /// Dump effective merged config as TOML and exit
    #[arg(long, global = true)]
    dump_config: bool,

    #[cfg(feature = "newspaper")]
    #[command(flatten)]
    newspaper: NewspaperArgs,
}

/// What a newspaper conversion takes. Every flag needs `--newspaper`, so other conversions are as they were.
#[cfg(feature = "newspaper")]
#[derive(clap::Args)]
struct NewspaperArgs {
    /// Read the input PDF as a newspaper of this publication profile
    #[arg(long, global = true, value_name = "PROFILE")]
    newspaper: Option<String>,

    /// Keep or leave out advertisements (default: include)
    #[arg(long, global = true, requires = "newspaper", value_parser = ["include", "exclude"])]
    ads: Option<String>,

    /// Pages to read, such as 1,3,5-7 (default: all)
    #[arg(long, global = true, requires = "newspaper")]
    pages: Option<String>,

    /// Also write the parse of the newspaper as JSON
    #[arg(long, global = true, requires = "newspaper", value_name = "FILE")]
    newspaper_json: Option<PathBuf>,

    /// Book title
    #[arg(long, global = true, requires = "newspaper")]
    title: Option<String>,

    /// Book authors
    #[arg(long, global = true, requires = "newspaper")]
    authors: Option<String>,

    /// Book language
    #[arg(long, global = true, requires = "newspaper")]
    language: Option<String>,

    /// Screen the book is made for (accepted; a newspaper book is the same for every screen)
    #[arg(long, global = true, requires = "newspaper")]
    output_profile: Option<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Convert an ebook (modern interface)
    Convert {
        /// Input file
        input: PathBuf,

        /// Output file
        #[arg(short, long)]
        output: PathBuf,

        /// Input format (auto-detected from extension if omitted)
        #[arg(long)]
        from: Option<String>,

        /// Output format (auto-detected from extension if omitted)
        #[arg(long)]
        to: Option<String>,
    },
}

/// Load config from global and project-local TOML files.
/// Later files override earlier ones. Missing files are silently ignored.
fn load_config() -> ConversionOptions {
    let mut opts = ConversionOptions::default();

    // 1. Global config: ~/.config/ebook-convert-rs/config.toml
    if let Some(config_dir) = dirs::config_dir() {
        let global_path = config_dir.join("ebook-convert-rs").join("config.toml");
        if let Ok(contents) = std::fs::read_to_string(&global_path) {
            match toml::from_str::<ConversionOptions>(&contents) {
                Ok(parsed) => opts = parsed,
                Err(e) => {
                    log::warn!("Failed to parse {}: {}", global_path.display(), e);
                }
            }
        }
    }

    // 2. Project-local config: ./.ebook-convert-rs.toml
    let local_path = PathBuf::from(".ebook-convert-rs.toml");
    if let Ok(contents) = std::fs::read_to_string(&local_path) {
        match toml::from_str::<ConversionOptions>(&contents) {
            Ok(parsed) => {
                merge_config(&mut opts, &parsed);
            }
            Err(e) => {
                log::warn!("Failed to parse {}: {}", local_path.display(), e);
            }
        }
    }

    opts
}

/// Merge `from` into `base`, overriding only non-default fields.
/// Since we can't easily detect which fields were set in the TOML,
/// the project-local config fully overrides the global config.
fn merge_config(base: &mut ConversionOptions, from: &ConversionOptions) {
    // We do a simple full override for project-local since serde(default)
    // fills in defaults for missing fields. A more granular merge would
    // require Option<T> wrappers for every field. For now, project-local
    // fully overrides global.
    *base = from.clone();
}

/// Apply CLI flags on top of config-loaded options.
/// Only overrides when the CLI flag was explicitly provided.
fn apply_cli_overrides(opts: &mut ConversionOptions, cli: &Cli) {
    // read a second time to learn whether --verbose was given; never exits, as under a test runner the process's
    // arguments are not the converter's
    let verbose_given = Cli::command()
        .try_get_matches_from(std::env::args_os())
        .is_ok_and(|m| m.value_source("verbose") == Some(clap::parser::ValueSource::CommandLine));

    if verbose_given {
        opts.verbose = cli.verbose;
    }

    if cli.extra_css.is_some() {
        opts.extra_css = cli.extra_css.clone();
    }

    if let Some(ref size_str) = cli.max_image_size {
        if let Some((w, h)) = parse_size(size_str) {
            opts.max_image_size = Some((w, h));
        }
    }

    if let Some(quality) = cli.jpeg_quality {
        opts.jpeg_quality = quality.clamp(1, 100);
    }

    if cli.debug_pipeline.is_some() {
        opts.debug_pipeline = cli.debug_pipeline.clone();
    }

    if let Some(ref engine_str) = cli.pdf_engine {
        opts.pdf_engine = match engine_str.as_str() {
            "image-only" => PdfEngine::ImageOnly,
            "text-only" => PdfEngine::TextOnly,
            _ => PdfEngine::Auto,
        };
    }

    if let Some(dpi) = cli.pdf_dpi {
        opts.pdf_dpi = dpi;
    }
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    // looked for before parsing, so that a build without the feature takes its arguments as it always did
    #[cfg(not(feature = "newspaper"))]
    if asks_for_newspaper(std::env::args_os()) {
        eprintln!(
            "Error: this build has no newspaper support: build it again with `cargo build --features newspaper`"
        );
        process::exit(1);
    }

    let cli = Cli::parse();

    // Handle --dump-config
    if cli.dump_config {
        let mut opts = load_config();
        apply_cli_overrides(&mut opts, &cli);
        match toml::to_string_pretty(&opts) {
            Ok(s) => {
                println!("{}", s);
                process::exit(0);
            }
            Err(e) => {
                eprintln!("Error serializing config: {}", e);
                process::exit(1);
            }
        }
    }

    let result = match &cli.command {
        Some(Commands::Convert {
            input,
            output,
            from,
            to,
        }) => run_conversion(
            input.clone(),
            output.clone(),
            from.clone(),
            to.clone(),
            &cli,
        ),
        None => {
            // Legacy mode: positional args
            match (&cli.input, &cli.output) {
                (Some(input), Some(output)) => {
                    run_conversion(input.clone(), output.clone(), None, None, &cli)
                }
                _ => {
                    eprintln!("Usage: ebook-convert-rs <input> <output> [options]");
                    eprintln!("   or: ebook-convert-rs convert <input> -o <output> [options]");
                    process::exit(1);
                }
            }
        }
    };

    if let Err(e) = result {
        eprintln!("Error: {:#}", e);
        process::exit(1);
    }
}

/// Whether `--newspaper` is among the arguments.
#[cfg(not(feature = "newspaper"))]
fn asks_for_newspaper(args: impl IntoIterator<Item = std::ffi::OsString>) -> bool {
    args.into_iter()
        .take_while(|a| a != "--")
        .any(|a| a == "--newspaper" || a.to_string_lossy().starts_with("--newspaper="))
}

/// Caps glibc's allocation arenas. A newspaper is read on many threads that each free large buffers, and with an
/// arena per thread the freed space stays with the process: its peak memory more than halves with two. Must run
/// before those threads start. `MALLOC_ARENA_MAX`, when set, is left in charge.
#[cfg(feature = "newspaper")]
fn limit_allocator_arenas() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
        // SAFETY: mallopt only sets a tuning value of the allocator; no memory is touched through it
        unsafe {
            libc::mallopt(libc::M_ARENA_MAX, 2);
        }
    }
}

/// The input plugin that reads a newspaper, from what was asked for.
#[cfg(feature = "newspaper")]
fn newspaper_input(
    profile: &str,
    args: &NewspaperArgs,
    input_format: EbookFormat,
    output_format: EbookFormat,
) -> Result<convert_newspaper::plugin::NewspaperInputPlugin> {
    use convert_newspaper::book::BookOptions;

    if input_format != EbookFormat::Pdf || output_format != EbookFormat::Epub {
        anyhow::bail!(
            "--newspaper makes an EPUB from a PDF, not {output_format} from {input_format}"
        );
    }
    let authors = args
        .authors
        .as_deref()
        .unwrap_or("")
        .split('&')
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_owned)
        .collect();
    Ok(convert_newspaper::plugin::NewspaperInputPlugin {
        profile: convert_newspaper::profile::Profile::load(profile)?,
        pages: args
            .pages
            .as_deref()
            .map(convert_newspaper::parse_page_list)
            .transpose()?,
        book: BookOptions {
            ads: args.ads.as_deref() != Some("exclude"),
            title: args.title.clone(),
            authors,
            language: args.language.clone().unwrap_or_else(|| "en".to_owned()),
        },
        parse_json: args.newspaper_json.clone(),
    })
}

/// The general options that change nothing about a newspaper book, as given.
#[cfg(feature = "newspaper")]
fn ignored_for_newspapers(cli: &Cli) -> Vec<&'static str> {
    [
        ("--extra-css", cli.extra_css.is_some()),
        ("--max-image-size", cli.max_image_size.is_some()),
        ("--jpeg-quality", cli.jpeg_quality.is_some()),
        ("--pdf-engine", cli.pdf_engine.is_some()),
        ("--pdf-dpi", cli.pdf_dpi.is_some()),
        ("--output-profile", cli.newspaper.output_profile.is_some()),
    ]
    .into_iter()
    .filter_map(|(flag, given)| given.then_some(flag))
    .collect()
}

fn run_conversion(
    input: PathBuf,
    output: PathBuf,
    from: Option<String>,
    to: Option<String>,
    cli: &Cli,
) -> Result<()> {
    // Detect formats
    let input_format = from
        .as_deref()
        .and_then(EbookFormat::from_extension)
        .or_else(|| {
            input
                .extension()
                .and_then(|e| e.to_str())
                .and_then(EbookFormat::from_extension)
        })
        .context("Cannot detect input format. Use --from to specify.")?;

    let output_format = to
        .as_deref()
        .and_then(EbookFormat::from_extension)
        .or_else(|| {
            output
                .extension()
                .and_then(|e| e.to_str())
                .and_then(EbookFormat::from_extension)
        })
        .context("Cannot detect output format. Use --to to specify.")?;

    log::info!(
        "Converting {} → {} : {} → {}",
        input.display(),
        output.display(),
        input_format,
        output_format
    );

    // Build options: config files → CLI overrides
    let mut options = load_config();
    apply_cli_overrides(&mut options, cli);
    options.input_format = Some(input_format);
    options.output_format = Some(output_format);

    // Get plugins
    #[cfg(feature = "newspaper")]
    let newspaper: Option<Box<dyn InputPlugin>> = match &cli.newspaper.newspaper {
        Some(profile) => {
            limit_allocator_arenas();
            for flag in ignored_for_newspapers(cli) {
                log::warn!("{flag} has no effect on a newspaper book");
            }
            Some(Box::new(newspaper_input(
                profile,
                &cli.newspaper,
                input_format,
                output_format,
            )?))
        }
        None => None,
    };
    #[cfg(not(feature = "newspaper"))]
    let newspaper: Option<Box<dyn InputPlugin>> = None;
    // a newspaper book is finished when its plugin returns it: no transforms
    let (input_plugin, transforms) = match newspaper {
        Some(plugin) => (plugin, Vec::new()),
        None => (
            get_input_plugin(input_format)?,
            get_transforms(input_format, output_format),
        ),
    };
    let output_plugin = get_output_plugin(output_format)?;

    // Build pipeline
    let mut builder = PipelineBuilder::new()
        .input(input_plugin)
        .output(output_plugin);

    for t in transforms {
        builder = builder.transform(t);
    }

    let pipeline = builder
        .progress_reporter(Box::new(|frac, msg| {
            if frac < 1.0 {
                log::info!("[{:3.0}%] {}", frac * 100.0, msg);
            } else {
                log::info!("Done!");
            }
        }))
        .build()
        .map_err(|e| anyhow::anyhow!("{}", e))?;

    pipeline
        .run(&input, &output, &options)
        .map_err(|e| anyhow::anyhow!("{}", e))?;

    Ok(())
}

fn get_input_plugin(format: EbookFormat) -> Result<Box<dyn InputPlugin>> {
    match format {
        EbookFormat::Pdf => Ok(Box::new(convert_input_pdf::PdfInputPlugin)),
        EbookFormat::Epub => Ok(Box::new(convert_input_epub::EpubInputPlugin)),
        EbookFormat::Html | EbookFormat::Xhtml => Ok(Box::new(convert_input_html::HtmlInputPlugin)),
        EbookFormat::Txt | EbookFormat::Markdown => Ok(Box::new(convert_input_txt::TxtInputPlugin)),
        EbookFormat::Mobi | EbookFormat::Azw | EbookFormat::Azw3 => {
            Ok(Box::new(convert_input_mobi::MobiInputPlugin))
        }
        EbookFormat::Docx => Ok(Box::new(convert_input_docx::DocxInputPlugin)),
        EbookFormat::Fb2 => Ok(Box::new(convert_input_fb2::Fb2InputPlugin)),
        EbookFormat::Rtf => Ok(Box::new(convert_input_rtf::RtfInputPlugin)),
        EbookFormat::Odt => Ok(Box::new(convert_input_odt::OdtInputPlugin)),
    }
}

fn get_output_plugin(format: EbookFormat) -> Result<Box<dyn OutputPlugin>> {
    match format {
        EbookFormat::Epub => Ok(Box::new(convert_output_epub::EpubOutputPlugin)),
        EbookFormat::Html | EbookFormat::Xhtml => {
            Ok(Box::new(convert_output_html::HtmlOutputPlugin))
        }
        EbookFormat::Txt => Ok(Box::new(convert_output_txt::TxtOutputPlugin)),
        EbookFormat::Pdf => Ok(Box::new(convert_output_pdf::PdfOutputPlugin)),
        EbookFormat::Mobi | EbookFormat::Azw | EbookFormat::Azw3 => {
            Ok(Box::new(convert_output_mobi::MobiOutputPlugin))
        }
        _ => anyhow::bail!("Unsupported output format: {}", format),
    }
}

fn get_transforms(
    _input_format: EbookFormat,
    _output_format: EbookFormat,
) -> Vec<Box<dyn Transform>> {
    convert_transforms::standard_transforms()
}

fn parse_size(s: &str) -> Option<(u32, u32)> {
    let parts: Vec<&str> = s.split('x').collect();
    if parts.len() == 2 {
        let w = parts[0].parse().ok()?;
        let h = parts[1].parse().ok()?;
        Some((w, h))
    } else {
        None
    }
}

#[cfg(all(test, feature = "newspaper"))]
mod tests {
    use super::*;

    fn parse(args: &str) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("ebook-convert-rs").chain(args.split(' ')))
    }

    #[test]
    fn newspaper_flags_are_read_in_both_modes() {
        for args in [
            "in.pdf out.epub --newspaper made --ads exclude --pages 1,3 --title T",
            "convert in.pdf -o out.epub --newspaper made --ads exclude --pages 1,3 --title T",
        ] {
            let cli = parse(args).unwrap();
            assert_eq!(cli.newspaper.newspaper.as_deref(), Some("made"), "{args}");
            assert_eq!(cli.newspaper.ads.as_deref(), Some("exclude"), "{args}");
        }
    }

    #[test]
    fn they_are_refused_without_a_newspaper() {
        for flag in [
            "--ads include",
            "--pages 1",
            "--newspaper-json a.json",
            "--title T",
            "--authors A",
            "--language en",
            "--output-profile kobo",
        ] {
            assert!(parse(&format!("in.pdf out.epub {flag}")).is_err(), "{flag}");
        }
        assert!(parse("in.pdf out.epub --newspaper made --ads some").is_err());
        assert!(parse("in.pdf out.epub").is_ok());
    }

    #[test]
    fn the_flags_reach_the_plugin() {
        let cli = parse(
            "in.pdf out.epub --newspaper ht --ads exclude --pages 2-3 --authors A&B --newspaper-json a.json",
        )
        .unwrap();
        let plugin =
            newspaper_input("ht", &cli.newspaper, EbookFormat::Pdf, EbookFormat::Epub).unwrap();
        assert_eq!(plugin.profile.name, "ht");
        assert_eq!(plugin.pages, Some(vec![2, 3]));
        assert!(!plugin.book.ads);
        assert_eq!(plugin.book.authors, ["A", "B"]);
        assert_eq!(plugin.book.language, "en");
        assert_eq!(plugin.parse_json, Some(PathBuf::from("a.json")));
    }

    /// A tiny PDF of one page: `(x, y from the top, size, font 1 or 2, text)`.
    fn made_pdf(lines: &[(u32, u32, u32, u32, String)]) -> Vec<u8> {
        let ops: String = lines
            .iter()
            .map(|(x, y, size, font, text)| {
                format!("BT /F{font} {size} Tf {x} {} Td ({text}) Tj ET\n", 800 - y)
            })
            .collect();
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R /Resources \
             << /Font << /F1 5 0 R /F2 6 0 R >> >> >>"
                .to_owned(),
            format!("<< /Length {} >>\nstream\n{ops}endstream", ops.len()),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold >>".to_owned(),
        ];
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (n, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.extend(format!("{} 0 obj\n{body}\nendobj\n", n + 1).into_bytes());
        }
        let start = out.len();
        let size = objects.len() + 1;
        out.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").into_bytes());
        for offset in offsets {
            out.extend(format!("{offset:010} 00000 n \n").into_bytes());
        }
        out.extend(
            format!("trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{start}\n%%EOF\n")
                .into_bytes(),
        );
        out
    }

    /// Runs poppler on a made-up page, through the whole conversion.
    #[test]
    fn a_made_up_issue_becomes_a_book() {
        use convert_utils::archive::{list_zip_entries, read_zip_entry};

        let mut lines = vec![(40, 80, 30, 2, "A Synthetic Headline".to_owned())];
        for column in 0..2 {
            for line in 0..20 {
                lines.push((
                    40 + 200 * column,
                    120 + 14 * line,
                    10,
                    1,
                    format!("plain words of column {column} line {line} go on"),
                ));
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let (pdf, profile, book, json) = (
            dir.path().join("made.pdf"),
            dir.path().join("made.toml"),
            dir.path().join("made.epub"),
            dir.path().join("made.json"),
        );
        std::fs::write(&pdf, made_pdf(&lines)).unwrap();
        std::fs::write(
            &profile,
            "body = '^Times'\nbody_sizes = [14, 16]\nhead = '^Helvetica'\nhead_min = 30\n",
        )
        .unwrap();
        let cli = Cli::try_parse_from([
            "ebook-convert-rs".as_ref(),
            pdf.as_os_str(),
            book.as_os_str(),
            "--newspaper".as_ref(),
            profile.as_os_str(),
            "--newspaper-json".as_ref(),
            json.as_os_str(),
            "--authors".as_ref(),
            "Made Up".as_ref(),
        ])
        .unwrap();
        run_conversion(pdf.clone(), book.clone(), None, None, &cli).unwrap();

        let names = list_zip_entries(&book).unwrap();
        for name in [
            "OEBPS/front.xhtml",
            "OEBPS/nav.xhtml",
            "OEBPS/a1.xhtml",
            "OEBPS/img/cover.jpg",
        ] {
            assert!(names.iter().any(|n| n == name), "{name}");
        }
        assert_eq!(names[0], "mimetype");
        let text = |name: &str| String::from_utf8(read_zip_entry(&book, name).unwrap()).unwrap();
        let article = text("OEBPS/a1.xhtml");
        assert!(article.contains("<h2>A Synthetic Headline</h2>"));
        assert!(
            article.find("column 0 line 19").unwrap() < article.find("column 1 line 0").unwrap()
        );
        let opf = text("OEBPS/content.opf");
        assert!(opf.contains("<dc:title>MADE made</dc:title>"), "{opf}");
        assert!(opf.contains("<dc:creator>Made Up</dc:creator>"));
        assert!(opf.contains("properties=\"cover-image\""));
        assert!(std::fs::read_to_string(&json)
            .unwrap()
            .contains("A Synthetic Headline"));
    }

    #[test]
    fn what_cannot_be_converted_is_refused() {
        let cli = parse("in.pdf out.epub --newspaper no-such-paper").unwrap();
        let error = newspaper_input(
            "no-such-paper",
            &cli.newspaper,
            EbookFormat::Pdf,
            EbookFormat::Epub,
        )
        .unwrap_err();
        assert!(
            format!("{error:#}").contains("no such profile"),
            "{error:#}"
        );
        for (from, to) in [
            (EbookFormat::Epub, EbookFormat::Epub),
            (EbookFormat::Pdf, EbookFormat::Mobi),
        ] {
            assert!(newspaper_input("ht", &cli.newspaper, from, to).is_err());
        }
    }
}

#[cfg(all(test, not(feature = "newspaper")))]
mod tests {
    use super::*;

    fn asks(args: &str) -> bool {
        asks_for_newspaper(args.split(' ').map(Into::into))
    }

    #[test]
    fn a_newspaper_is_noticed_and_nothing_else() {
        assert!(asks("x in.pdf out.epub --newspaper made --ads exclude"));
        assert!(asks("x in.pdf out.epub --newspaper=made"));
        assert!(!asks("x in.pdf out.epub --newspaper-json a.json"));
        assert!(!asks("x -- --newspaper"));
        assert!(Cli::try_parse_from(["x", "in.pdf", "out.epub", "--ads", "include"]).is_err());
    }
}
