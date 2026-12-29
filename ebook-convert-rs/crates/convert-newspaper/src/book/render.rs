//! Pictures cut out of pages drawn by `pdftoppm`: each page is drawn once, to PPM (compressing a temporary PNG
//! takes ten times as long as drawing the page), and every picture is written as a JPEG.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;

use fast_image_resize as fir;
use jpeg_encoder::{ChromaSubsamplingMethod, ColorType, Encoder, SamplingFactor};
use rayon::prelude::*;

use crate::extract::{poppler, Rect, K};
use crate::{Error, Result};

/// Resolution pages are drawn at.
const DPI: f64 = 150.0;
/// The most pixels a drawn page may have. The Python parser reads it with Pillow, which refuses more than this as a
/// decompression bomb.
const MAX_PIXELS: u64 = 2 * 89_478_485;
/// Pages drawn at once, at most.
const MAX_WORKERS: usize = 8;

/// A picture to be cut from a page.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Picture {
    /// The page, from 1.
    pub page: i64,
    /// The part wanted, in units; `None` for the whole page.
    pub rect: Option<Rect>,
    /// A wider cut is shrunk to this many pixels.
    pub width: usize,
    /// JPEG quality.
    pub quality: u8,
}

/// An RGB picture, three bytes a pixel, row by row.
struct Image {
    width: usize,
    height: usize,
    data: Vec<u8>,
}

fn unreadable(reason: &str) -> Error {
    Error::Output {
        tool: "pdftoppm",
        reason: reason.to_owned(),
    }
}

/// The next number of a PPM header, past white space and comments.
fn header_number(data: &[u8], at: &mut usize) -> Option<u64> {
    loop {
        match data.get(*at)? {
            b'#' => {
                while *data.get(*at)? != b'\n' {
                    *at += 1;
                }
            }
            b if b.is_ascii_whitespace() => *at += 1,
            _ => break,
        }
    }
    let start = *at;
    while data.get(*at).is_some_and(u8::is_ascii_digit) {
        *at += 1;
    }
    std::str::from_utf8(&data[start..*at]).ok()?.parse().ok()
}

/// Reads a binary PPM of 8 bits a channel.
fn parse_ppm(mut data: Vec<u8>) -> Result<Image> {
    let bad = || unreadable("not a PPM picture");
    if !data.starts_with(b"P6") {
        return Err(bad());
    }
    let mut at = 2;
    let width = header_number(&data, &mut at).ok_or_else(bad)?;
    let height = header_number(&data, &mut at).ok_or_else(bad)?;
    let most = header_number(&data, &mut at).ok_or_else(bad)?;
    // one white space character ends the header
    at += 1;
    if most != 255 || width == 0 || height == 0 {
        return Err(bad());
    }
    if width.saturating_mul(height) > MAX_PIXELS {
        return Err(unreadable("a page too large to draw"));
    }
    let (width, height) = (width as usize, height as usize);
    let length = width * height * 3;
    if data.len() < at || data.len() - at < length {
        return Err(unreadable("a picture that stops short"));
    }
    data.drain(..at);
    data.truncate(length);
    Ok(Image {
        width,
        height,
        data,
    })
}

/// Draws one page. `size`: the page's width and height in units, to refuse one too large before it is drawn.
fn draw(pdf: &Path, page: i64, size: (f64, f64)) -> Result<Image> {
    let scale = DPI / 72.0 / K;
    if (size.0 * scale) * (size.1 * scale) > MAX_PIXELS as f64 {
        return Err(unreadable("a page too large to draw"));
    }
    let folder = poppler::private_folder()?;
    let stem = folder.path().join("p");
    let number = page.to_string();
    let dpi = format!("{DPI}");
    poppler::run(
        "pdftoppm",
        &[
            OsStr::new("-q"),
            OsStr::new("-r"),
            OsStr::new(&dpi),
            OsStr::new("-f"),
            OsStr::new(&number),
            OsStr::new("-l"),
            OsStr::new(&number),
            OsStr::new("-singlefile"),
            pdf.as_os_str(),
            stem.as_os_str(),
        ],
    )?;
    let path = folder.path().join("p.ppm");
    let mut data = Vec::new();
    std::fs::File::open(&path)
        .and_then(|file| file.take(MAX_PIXELS * 3 + 1024).read_to_end(&mut data))
        .map_err(|e| Error::io("read", &path, e))?;
    parse_ppm(data)
}

/// `[left, top, right, bottom]` in pixels of the part of a picture a box in units covers, at least one pixel each
/// way.
fn pixels(width: usize, height: usize, rect: Rect) -> [usize; 4] {
    let scale = DPI / 72.0 / K;
    // halves to even, as Python rounds
    let [x1, y1, x2, y2] = rect.map(|v| (v * scale).round_ties_even() as i64);
    let (w, h) = (width as i64, height as i64);
    let left = x1.clamp(0, w - 1);
    let top = y1.clamp(0, h - 1);
    let right = x2.max(x1.saturating_add(1)).clamp(left + 1, w);
    let bottom = y2.max(y1.saturating_add(1)).clamp(top + 1, h);
    [left, top, right, bottom].map(|v| v as usize)
}

fn crop(image: &Image, rect: Rect) -> Image {
    let [left, top, right, bottom] = pixels(image.width, image.height, rect);
    let mut data = Vec::with_capacity((right - left) * (bottom - top) * 3);
    for row in top..bottom {
        let start = (row * image.width + left) * 3;
        data.extend_from_slice(&image.data[start..start + (right - left) * 3]);
    }
    Image {
        width: right - left,
        height: bottom - top,
        data,
    }
}

/// Shrinks a picture wider than `width`, keeping its shape; bicubic, as Pillow resizes.
fn shrink(image: Image, width: usize) -> Result<Image> {
    if image.width <= width {
        return Ok(image);
    }
    let height = (image.height as f64 * width as f64 / image.width as f64)
        .round_ties_even()
        .max(1.0) as usize;
    let failed = |e: String| unreadable(&format!("cannot resize: {e}"));
    let source = fir::images::Image::from_vec_u8(
        image.width as u32,
        image.height as u32,
        image.data,
        fir::PixelType::U8x3,
    )
    .map_err(|e| failed(e.to_string()))?;
    let mut target = fir::images::Image::new(width as u32, height as u32, fir::PixelType::U8x3);
    let options = fir::ResizeOptions::new()
        .resize_alg(fir::ResizeAlg::Convolution(fir::FilterType::CatmullRom));
    fir::Resizer::new()
        .resize(&source, &mut target, &options)
        .map_err(|e| failed(e.to_string()))?;
    Ok(Image {
        width,
        height,
        data: target.into_vec(),
    })
}

fn jpeg(image: &Image, quality: u8) -> Result<Vec<u8>> {
    let failed = |e: String| unreadable(&format!("cannot write a JPEG: {e}"));
    let side = |v: usize| u16::try_from(v).map_err(|e| failed(e.to_string()));
    let (width, height) = (side(image.width)?, side(image.height)?);
    let mut out = Vec::new();
    let mut encoder = Encoder::new(&mut out, quality);
    // what Pillow does at this quality with `optimize`
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    // its default keeps one sample of each block, which frays coloured type
    encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Average);
    encoder.set_optimized_huffman_tables(true);
    encoder
        .encode(&image.data, width, height, ColorType::Rgb)
        .map_err(|e| failed(e.to_string()))?;
    Ok(out)
}

/// Every picture as a JPEG, in the order asked for. `sizes`: each page's width and height in units.
pub(super) fn pictures(
    pdf: &Path,
    wanted: &[Picture],
    sizes: &BTreeMap<i64, (f64, f64)>,
) -> Result<Vec<Vec<u8>>> {
    let mut pages: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    for (i, picture) in wanted.iter().enumerate() {
        pages.entry(picture.page).or_default().push(i);
    }
    let workers = std::thread::available_parallelism()
        .map_or(2, usize::from)
        .min(MAX_WORKERS);
    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(workers)
        .build()
        .map_err(|e| Error::Tool {
            tool: "pdftoppm".into(),
            reason: e.to_string(),
        })?;
    let pages: Vec<(i64, Vec<usize>)> = pages.into_iter().collect();
    let done: Vec<Vec<(usize, Vec<u8>)>> = pool.install(|| {
        pages
            .par_iter()
            .map(|(page, places)| {
                let size = sizes.get(page).copied().unwrap_or_default();
                let drawn = draw(pdf, *page, size)?;
                places
                    .iter()
                    .map(|&i| {
                        let picture = wanted[i];
                        let all = [
                            0.0,
                            0.0,
                            drawn.width as f64 * 72.0 * K / DPI,
                            drawn.height as f64 * 72.0 * K / DPI,
                        ];
                        let cut = crop(&drawn, picture.rect.unwrap_or(all));
                        Ok((i, jpeg(&shrink(cut, picture.width)?, picture.quality)?))
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()
    })?;
    let mut out = vec![Vec::new(); wanted.len()];
    for (i, data) in done.into_iter().flatten() {
        out[i] = data;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppm(width: usize, height: usize) -> Vec<u8> {
        let mut out = format!("P6\n# made up\n{width} {height}\n255\n").into_bytes();
        out.extend((0..width * height * 3).map(|i| (i % 251) as u8));
        out
    }

    #[test]
    fn a_ppm_is_read_and_a_bad_one_refused() {
        let image = parse_ppm(ppm(4, 3)).unwrap();
        assert_eq!((image.width, image.height, image.data.len()), (4, 3, 36));
        assert_eq!(image.data[..4], [0, 1, 2, 3]);
        assert!(parse_ppm(b"P5\n1 1\n255\n\0".to_vec()).is_err());
        assert!(parse_ppm(b"P6\n2 2\n255\n\0\0\0".to_vec()).is_err());
        assert!(parse_ppm(b"P6\n2 2\n65535\n".to_vec()).is_err());
        // refused from its header alone
        let huge = parse_ppm(b"P6\n100000 100000\n255\n".to_vec())
            .err()
            .unwrap();
        assert!(huge.to_string().contains("too large"), "{huge}");
    }

    #[test]
    fn boxes_are_cut_inside_the_page() {
        // 72 units are 100 pixels at this resolution
        assert_eq!(
            pixels(1000, 800, [72.0, 36.0, 144.0, 72.0]),
            [100, 50, 200, 100]
        );
        // halves go to the even number: 12.6 units are 17.5 pixels, 23.4 are 32.5
        assert_eq!(
            pixels(1000, 800, [12.6, 12.6, 23.4, 23.4]),
            [18, 18, 32, 32]
        );
        assert_eq!(pixels(100, 80, [-50.0, -50.0, 9e9, 9e9]), [0, 0, 100, 80]);
        // nothing left is still a pixel
        assert_eq!(pixels(100, 80, [9e9, 9e9, 9e9, 9e9]), [99, 79, 100, 80]);
    }

    #[test]
    fn a_wide_picture_is_shrunk_and_written() {
        let image = parse_ppm(ppm(300, 90)).unwrap();
        let small = shrink(crop(&image, [0.0, 0.0, 216.0, 64.8]), 100).unwrap();
        assert_eq!((small.width, small.height), (100, 30));
        let data = jpeg(&small, 65).unwrap();
        assert_eq!(&data[..2], [0xff, 0xd8]);
        let kept = shrink(parse_ppm(ppm(80, 40)).unwrap(), 100).unwrap();
        assert_eq!((kept.width, kept.height), (80, 40));
    }

    #[test]
    fn a_page_too_large_is_not_drawn() {
        let error = draw(Path::new("/no/such.pdf"), 1, (21_600.0, 21_600.0))
            .err()
            .unwrap();
        assert!(error.to_string().contains("too large"), "{error}");
    }
}
