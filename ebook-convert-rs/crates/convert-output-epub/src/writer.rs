//! EPUB writer — assembles a valid EPUB file from BookDocument.

use std::path::Path;

use rayon::prelude::*;

use convert_core::book::{BookDocument, ManifestData};
use convert_core::error::{ConvertError, Result};
use convert_core::options::ConversionOptions;
use convert_utils::archive::ZipBuilder;
use convert_utils::xml::XmlBuilder;

/// Write a BookDocument as an EPUB file.
pub fn write_epub(
    book: &BookDocument,
    output_path: &Path,
    options: &ConversionOptions,
) -> Result<()> {
    let mut zip = ZipBuilder::new(output_path)
        .map_err(|e| ConvertError::Epub(format!("Failed to create EPUB: {}", e)))?;

    // 1. mimetype (must be first, stored uncompressed)
    zip.add_stored("mimetype", b"application/epub+zip")
        .map_err(|e| ConvertError::Epub(format!("Failed to write mimetype: {}", e)))?;

    // 2. META-INF/container.xml
    let container_xml = generate_container_xml();
    zip.add_file("META-INF/container.xml", container_xml.as_bytes())
        .map_err(|e| ConvertError::Epub(format!("Failed to write container.xml: {}", e)))?;

    // 3. Pre-resolve Lazy items in parallel, then write all content to zip sequentially
    // Collect items that need lazy loading
    let lazy_items: Vec<(String, std::path::PathBuf)> = book
        .manifest
        .iter()
        .filter_map(|item| {
            if let ManifestData::Lazy(ref file_path) = item.data {
                Some((item.href.clone(), file_path.clone()))
            } else {
                None
            }
        })
        .collect();

    // Read lazy files in parallel
    let lazy_data: Vec<(String, std::result::Result<Vec<u8>, ConvertError>)> = lazy_items
        .into_par_iter()
        .map(|(href, file_path)| {
            let result = std::fs::read(&file_path).map_err(|e| {
                ConvertError::Epub(format!(
                    "Failed to read lazy content {}: {}",
                    file_path.display(),
                    e
                ))
            });
            (href, result)
        })
        .collect();

    // Build href→data lookup for lazy items
    let mut lazy_map: std::collections::HashMap<String, Vec<u8>> = std::collections::HashMap::new();
    for (href, result) in lazy_data {
        lazy_map.insert(href, result?);
    }

    // Write all content to zip sequentially
    for item in book.manifest.iter() {
        let path = format!("OEBPS/{}", item.href);
        let is_precompressed = is_precompressed_media(&item.media_type);
        match &item.data {
            ManifestData::Xhtml(s) => {
                zip.add_file(&path, s.as_bytes())
                    .map_err(|e| ConvertError::Epub(format!("Failed to write {}: {}", path, e)))?;
            }
            ManifestData::Css(s) => {
                zip.add_file(&path, s.as_bytes())
                    .map_err(|e| ConvertError::Epub(format!("Failed to write {}: {}", path, e)))?;
            }
            ManifestData::Binary(b) => {
                if is_precompressed {
                    zip.add_stored(&path, b).map_err(|e| {
                        ConvertError::Epub(format!("Failed to write {}: {}", path, e))
                    })?;
                } else {
                    zip.add_file(&path, b).map_err(|e| {
                        ConvertError::Epub(format!("Failed to write {}: {}", path, e))
                    })?;
                }
            }
            ManifestData::Lazy(_) => {
                if let Some(data) = lazy_map.get(&item.href) {
                    if is_precompressed {
                        zip.add_stored(&path, data).map_err(|e| {
                            ConvertError::Epub(format!("Failed to write {}: {}", path, e))
                        })?;
                    } else {
                        zip.add_file(&path, data).map_err(|e| {
                            ConvertError::Epub(format!("Failed to write {}: {}", path, e))
                        })?;
                    }
                }
            }
            ManifestData::Empty => continue,
        }
    }

    // 4. OPF package document
    let opf = generate_opf(book, options);
    zip.add_file("OEBPS/content.opf", opf.as_bytes())
        .map_err(|e| ConvertError::Epub(format!("Failed to write content.opf: {}", e)))?;

    // 5. NCX navigation document (EPUB 2)
    let ncx = generate_ncx(book);
    zip.add_file("OEBPS/toc.ncx", ncx.as_bytes())
        .map_err(|e| ConvertError::Epub(format!("Failed to write toc.ncx: {}", e)))?;

    zip.finish()
        .map_err(|e| ConvertError::Epub(format!("Failed to finalize EPUB: {}", e)))?;

    log::info!("EPUB written successfully: {}", output_path.display());
    Ok(())
}

/// Check if a media type is already compressed (deflating would waste CPU).
fn is_precompressed_media(media_type: &str) -> bool {
    matches!(
        media_type,
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/avif"
            | "audio/mpeg"
            | "audio/ogg"
            | "video/mp4"
            | "application/x-font-opentype"
            | "application/x-font-truetype"
    )
}

fn generate_container_xml() -> String {
    let mut xml = XmlBuilder::new();
    xml.open_tag(
        "container",
        &[
            ("version", "1.0"),
            ("xmlns", "urn:oasis:names:tc:opendocument:xmlns:container"),
        ],
    )
    .open_tag("rootfiles", &[])
    .empty_tag(
        "rootfile",
        &[
            ("full-path", "OEBPS/content.opf"),
            ("media-type", "application/oebps-package+xml"),
        ],
    )
    .close_tag("rootfiles")
    .close_tag("container");
    xml.build()
}

fn generate_opf(book: &BookDocument, _options: &ConversionOptions) -> String {
    let uid = book
        .uid
        .as_deref()
        .unwrap_or("urn:uuid:00000000-0000-0000-0000-000000000000");
    let title = book.metadata.title().unwrap_or("Untitled");
    let language = book.metadata.language().unwrap_or("en");
    let epub3 = book.epub3.as_ref();

    let mut xml = XmlBuilder::new();
    xml.open_tag(
        "package",
        &[
            ("xmlns", "http://www.idpf.org/2007/opf"),
            ("unique-identifier", "bookid"),
            ("version", if epub3.is_some() { "3.0" } else { "2.0" }),
        ],
    );

    // Metadata
    xml.open_tag(
        "metadata",
        &[
            ("xmlns:dc", "http://purl.org/dc/elements/1.1/"),
            ("xmlns:opf", "http://www.idpf.org/2007/opf"),
        ],
    );
    xml.text_element("dc:title", title, &[]);
    xml.text_element("dc:language", language, &[]);
    xml.text_element("dc:identifier", uid, &[("id", "bookid")]);

    for author in book.metadata.authors() {
        // EPUB 3 has no opf:role attribute
        let role: &[(&str, &str)] = match epub3 {
            Some(_) => &[],
            None => &[("opf:role", "aut")],
        };
        xml.text_element("dc:creator", author, role);
    }

    if let Some(desc) = book.metadata.description() {
        xml.text_element("dc:description", desc, &[]);
    }
    if let Some(publisher) = book.metadata.publisher() {
        xml.text_element("dc:publisher", publisher, &[]);
    }
    if let Some(date) = book.metadata.date() {
        xml.text_element("dc:date", date, &[]);
    }
    if let Some(package) = epub3 {
        xml.text_element(
            "meta",
            &package.modified,
            &[("property", "dcterms:modified")],
        );
        // how EPUB 2 readers find the cover
        xml.empty_tag("meta", &[("name", "cover"), ("content", &package.cover_id)]);
    }

    xml.close_tag("metadata");

    // Manifest
    xml.open_tag("manifest", &[]);
    xml.empty_tag(
        "item",
        &[
            ("id", "ncx"),
            ("href", "toc.ncx"),
            ("media-type", "application/x-dtbncx+xml"),
        ],
    );

    for item in book.manifest.iter() {
        let mut attrs = vec![
            ("id", item.id.as_str()),
            ("href", item.href.as_str()),
            ("media-type", item.media_type.as_str()),
        ];
        if let Some(package) = epub3 {
            if item.id == package.nav_id {
                attrs.push(("properties", "nav"));
            } else if item.id == package.cover_id {
                attrs.push(("properties", "cover-image"));
            }
        }
        xml.empty_tag("item", &attrs);
    }
    xml.close_tag("manifest");

    // Spine
    xml.open_tag("spine", &[("toc", "ncx")]);
    for spine_item in book.spine.iter() {
        if spine_item.linear {
            xml.empty_tag("itemref", &[("idref", &spine_item.idref)]);
        } else {
            xml.empty_tag("itemref", &[("idref", &spine_item.idref), ("linear", "no")]);
        }
    }
    xml.close_tag("spine");

    // Guide
    if !book.guide.is_empty() {
        xml.open_tag("guide", &[]);
        for guide_ref in book.guide.iter() {
            xml.empty_tag(
                "reference",
                &[
                    ("type", &guide_ref.ref_type),
                    ("title", &guide_ref.title),
                    ("href", &guide_ref.href),
                ],
            );
        }
        xml.close_tag("guide");
    }

    xml.close_tag("package");
    xml.build()
}

fn generate_ncx(book: &BookDocument) -> String {
    let uid = book
        .uid
        .as_deref()
        .unwrap_or("urn:uuid:00000000-0000-0000-0000-000000000000");
    let title = book.metadata.title().unwrap_or("Untitled");

    // the flat contents below are kept as they were for every book that does not ask for EPUB 3
    let nested = book.epub3.is_some();
    let depth = if nested {
        toc_depth(&book.toc.entries).max(1).to_string()
    } else {
        "1".to_string()
    };

    let mut xml = XmlBuilder::new();
    if !nested {
        xml.raw("<!DOCTYPE ncx PUBLIC \"-//NISO//DTD ncx 2005-1//EN\" \"http://www.daisy.org/z3986/2005/ncx-2005-1.dtd\">\n");
    }
    xml.open_tag(
        "ncx",
        &[
            ("xmlns", "http://www.daisy.org/z3986/2005/ncx/"),
            ("version", "2005-1"),
        ],
    );

    // Head
    xml.open_tag("head", &[]);
    xml.empty_tag("meta", &[("name", "dtb:uid"), ("content", uid)]);
    xml.empty_tag("meta", &[("name", "dtb:depth"), ("content", &depth)]);
    xml.empty_tag("meta", &[("name", "dtb:totalPageCount"), ("content", "0")]);
    xml.empty_tag("meta", &[("name", "dtb:maxPageNumber"), ("content", "0")]);
    xml.close_tag("head");

    // Doc title
    xml.open_tag("docTitle", &[]);
    xml.text_element("text", title, &[]);
    xml.close_tag("docTitle");

    // Nav map
    xml.open_tag("navMap", &[]);
    let mut play_order = 1;
    if nested {
        write_ncx_tree(&mut xml, &book.toc.entries, &mut play_order);
    } else {
        for entry in book.toc.iter_depth_first() {
            write_ncx_nav_point(&mut xml, entry, &mut play_order);
        }
    }
    xml.close_tag("navMap");

    xml.close_tag("ncx");
    xml.build()
}

/// How many levels the contents have.
fn toc_depth(entries: &[convert_core::book::TocEntry]) -> usize {
    entries
        .iter()
        .map(|e| 1 + toc_depth(&e.children))
        .max()
        .unwrap_or(0)
}

/// Each entry's children inside it, numbered in reading order.
fn write_ncx_tree(
    xml: &mut XmlBuilder,
    entries: &[convert_core::book::TocEntry],
    play_order: &mut u32,
) {
    for entry in entries {
        open_ncx_nav_point(xml, entry, *play_order);
        *play_order += 1;
        write_ncx_tree(xml, &entry.children, play_order);
        xml.close_tag("navPoint");
    }
}

fn open_ncx_nav_point(xml: &mut XmlBuilder, entry: &convert_core::book::TocEntry, order: u32) {
    let id = format!("navPoint-{}", order);
    let po = order.to_string();
    xml.open_tag("navPoint", &[("id", &id), ("playOrder", &po)]);
    xml.open_tag("navLabel", &[]);
    xml.text_element("text", &entry.title, &[]);
    xml.close_tag("navLabel");
    xml.empty_tag("content", &[("src", &entry.href)]);
}

fn write_ncx_nav_point(
    xml: &mut XmlBuilder,
    entry: &convert_core::book::TocEntry,
    play_order: &mut u32,
) {
    open_ncx_nav_point(xml, entry, *play_order);
    // Note: children are handled by the depth-first iterator already flattening them
    xml.close_tag("navPoint");
    *play_order += 1;
}

#[cfg(test)]
mod tests {
    use super::*;
    use convert_core::book::{BookDocument, ManifestData, ManifestItem, TocEntry};

    fn make_test_book() -> BookDocument {
        let mut book = BookDocument::new();
        book.uid = Some("test-uid-123".to_string());
        book.metadata.set_title("Test Book");
        book.metadata.add("creator", "Test Author");
        book.metadata.set("language", "en");

        let xhtml = "<html><body><p>Hello</p></body></html>".to_string();
        let item = ManifestItem::new(
            "ch1",
            "chapter1.xhtml",
            "application/xhtml+xml",
            ManifestData::Xhtml(xhtml),
        );
        book.manifest.add(item);
        book.spine.push("ch1", true);
        book.toc.add(TocEntry::new("Chapter 1", "chapter1.xhtml"));

        book
    }

    #[test]
    fn test_generate_container_xml() {
        let xml = generate_container_xml();
        assert!(xml.contains("OEBPS/content.opf"));
        assert!(xml.contains("urn:oasis:names:tc:opendocument:xmlns:container"));
    }

    #[test]
    fn test_generate_opf() {
        let book = make_test_book();
        let opts = ConversionOptions::default();
        let opf = generate_opf(&book, &opts);
        assert!(opf.contains("<dc:title>Test Book</dc:title>"));
        assert!(opf.contains("chapter1.xhtml"));
        assert!(opf.contains("idref=\"ch1\""));
    }

    #[test]
    fn test_generate_ncx() {
        let book = make_test_book();
        let ncx = generate_ncx(&book);
        assert!(ncx.contains("Chapter 1"));
        assert!(ncx.contains("chapter1.xhtml"));
        assert!(ncx.contains("navPoint"));
    }

    #[test]
    fn test_write_epub() {
        let book = make_test_book();
        let opts = ConversionOptions::default();
        let tmp = std::env::temp_dir().join("test_output.epub");
        write_epub(&book, &tmp, &opts).unwrap();
        assert!(tmp.exists());
        assert!(std::fs::metadata(&tmp).unwrap().len() > 0);
        std::fs::remove_file(&tmp).ok();
    }

    fn nested_book() -> BookDocument {
        let mut book = make_test_book();
        book.toc.entries[0].add_child(TocEntry::new("Part 1", "chapter1.xhtml#one"));
        book.toc
            .add(TocEntry::new("Chapter 2", "chapter1.xhtml#two"));
        book.manifest.add(ManifestItem::new(
            "cover",
            "cover.jpg",
            "image/jpeg",
            ManifestData::Binary(vec![0]),
        ));
        book
    }

    /// Books that do not ask for EPUB 3, nested contents and all, come out as they always have.
    #[test]
    fn test_without_epub3_the_package_is_unchanged() {
        let book = nested_book();
        let opf = generate_opf(&book, &ConversionOptions::default());
        assert!(opf.contains("version=\"2.0\""));
        assert!(opf.contains("<dc:creator opf:role=\"aut\">Test Author</dc:creator>"));
        for added in ["properties", "dcterms", "name=\"cover\""] {
            assert!(!opf.contains(added), "{added}");
        }
        let ncx = generate_ncx(&book);
        assert!(ncx.contains("<!DOCTYPE ncx"));
        assert!(ncx.contains("<meta name=\"dtb:depth\" content=\"1\"/>"));
        // every point is closed before the next one opens
        let tags: Vec<&str> = ncx
            .lines()
            .map(str::trim)
            .filter(|l| l.starts_with("<navPoint") || l.starts_with("</navPoint"))
            .collect();
        assert_eq!(tags.len(), 6);
        for pair in tags.chunks(2) {
            assert!(pair[0].starts_with("<navPoint") && pair[1] == "</navPoint>");
        }
    }

    #[test]
    fn test_epub3_package_nests_the_contents_and_names_nav_and_cover() {
        let mut book = nested_book();
        book.epub3 = Some(convert_core::book::Epub3 {
            modified: "2026-01-01T00:00:00Z".to_string(),
            nav_id: "ch1".to_string(),
            cover_id: "cover".to_string(),
        });
        let opf = generate_opf(&book, &ConversionOptions::default());
        assert!(opf.contains("version=\"3.0\""));
        assert!(opf.contains("<meta property=\"dcterms:modified\">2026-01-01T00:00:00Z</meta>"));
        assert!(opf.contains("<meta name=\"cover\" content=\"cover\"/>"));
        assert!(opf.contains("<dc:creator>Test Author</dc:creator>"));
        assert!(opf.contains("media-type=\"application/xhtml+xml\" properties=\"nav\""));
        assert!(opf.contains("media-type=\"image/jpeg\" properties=\"cover-image\""));
        let ncx = generate_ncx(&book);
        assert!(!ncx.contains("DOCTYPE"));
        assert!(ncx.contains("<meta name=\"dtb:depth\" content=\"2\"/>"));
        let tags: Vec<String> = ncx
            .lines()
            .map(str::trim)
            .filter(|l| l.contains("navPoint") || l.starts_with("<content"))
            .map(str::to_string)
            .collect();
        assert_eq!(
            tags,
            [
                "<navPoint id=\"navPoint-1\" playOrder=\"1\">",
                "<content src=\"chapter1.xhtml\"/>",
                "<navPoint id=\"navPoint-2\" playOrder=\"2\">",
                "<content src=\"chapter1.xhtml#one\"/>",
                "</navPoint>",
                "</navPoint>",
                "<navPoint id=\"navPoint-3\" playOrder=\"3\">",
                "<content src=\"chapter1.xhtml#two\"/>",
                "</navPoint>",
            ]
        );
    }
}
