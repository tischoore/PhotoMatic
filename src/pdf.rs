//! A minimal, streaming PDF 1.4 writer — just what the album export needs: pages of a given
//! size, vector paths (fill, even-odd fill, clip), affine transforms, and JPEG/PNG images.
//! Kept free of NWG and WIC so it is unit-tested on its own.
//!
//! Objects are written to the output as soon as they are added (only their byte offsets are
//! kept for the cross-reference table), so an album of full-resolution photos is never held in
//! memory all at once. No compression library is needed: a JPEG goes in as-is (`DCTDecode`),
//! and a PNG's `IDAT` data already *is* a zlib stream of PNG-predicted rows, which PDF's
//! `FlateDecode` filter reads directly given the matching `/DecodeParms`.

use std::io::{self, Write};

/// Object 1 is always the catalog and object 2 the page tree; both are written last, by
/// `finish`, once every page is known.
const CATALOG_ID: u32 = 1;
const PAGES_ID: u32 = 2;

/// An image added to the document, to be drawn on any number of pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageRef {
    pub id: u32,
    /// Its size in pixels.
    pub size: (u32, u32),
}

impl ImageRef {
    /// The name a page's resources give it, e.g. `Im7`.
    pub fn name(&self) -> String {
        format!("Im{}", self.id)
    }
}

/// What a JPEG's frame header says: its size in pixels and number of colour components (1 =
/// grey, 3 = YCbCr/RGB, 4 = CMYK).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegInfo {
    pub size: (u32, u32),
    pub components: u8,
}

/// Reads a JPEG's size and component count from its first start-of-frame marker (any of
/// SOF0–SOF15 except DHT/JPG/DAC), walking the marker segments from the start of the file.
/// `None` if `bytes` isn't a JPEG or no frame header is found.
pub fn jpeg_info(bytes: &[u8]) -> Option<JpegInfo> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        // Fill bytes, and markers without a length.
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let length = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        let is_frame = (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_frame {
            let segment = bytes.get(i + 4..i + 2 + length)?;
            if segment.len() < 6 {
                return None;
            }
            let height = u16::from_be_bytes([segment[1], segment[2]]) as u32;
            let width = u16::from_be_bytes([segment[3], segment[4]]) as u32;
            return Some(JpegInfo { size: (width, height), components: segment[5] });
        }
        if marker == 0xDA || length < 2 {
            return None;
        }
        i += 2 + length;
    }
    None
}

/// A PNG's size and its image data (every `IDAT` chunk's payload, concatenated), as
/// `PdfWriter::add_png` embeds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PngData {
    pub size: (u32, u32),
    pub idat: Vec<u8>,
}

/// Splits a PNG into its size and image data. Only 8-bit RGB (colour type 2), non-interlaced
/// PNGs are accepted — what the export's encoder writes — since only those map directly onto a
/// PDF `/DeviceRGB` image with a PNG predictor.
pub fn parse_png(bytes: &[u8]) -> Result<PngData, String> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() < 8 || bytes[..8] != SIGNATURE {
        return Err("Not a PNG image".to_string());
    }
    let mut i = 8;
    let mut size = None;
    let mut idat = Vec::new();
    while i + 8 <= bytes.len() {
        let length = u32::from_be_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]) as usize;
        let kind = &bytes[i + 4..i + 8];
        let data = bytes.get(i + 8..i + 8 + length).ok_or("Truncated PNG image")?;
        match kind {
            b"IHDR" => {
                if data.len() < 13 {
                    return Err("Bad PNG header".to_string());
                }
                let width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                let height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                let (bit_depth, color_type, interlace) = (data[8], data[9], data[12]);
                if bit_depth != 8 || color_type != 2 || interlace != 0 {
                    return Err("Only 8-bit RGB, non-interlaced PNG images can be embedded".to_string());
                }
                size = Some((width, height));
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        // Length, type, data and CRC.
        i += 12 + length;
    }
    let size = size.ok_or("PNG image has no header")?;
    if idat.is_empty() {
        return Err("PNG image has no image data".to_string());
    }
    Ok(PngData { size, idat })
}

/// A number as PDF content wants it: at most four decimals, no trailing zeros, no `-0`.
pub fn num(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_string();
    }
    let text = format!("{value:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" || text.is_empty() {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// An affine transform as PDF's `cm` operator takes it: `[a b c d e f]` maps `(x, y)` to
/// `(a·x + c·y + e, b·x + d·y + f)`.
pub type Matrix = [f64; 6];

/// Builds one page's content stream from drawing operators.
#[derive(Debug, Default)]
pub struct ContentBuilder {
    ops: String,
    images: Vec<ImageRef>,
    /// The fill opacities (alpha bytes) the page uses, each a graphics state in its resources.
    fill_alphas: Vec<u8>,
}

impl ContentBuilder {
    pub fn new() -> ContentBuilder {
        ContentBuilder::default()
    }

    fn op(&mut self, text: &str) {
        self.ops.push_str(text);
        self.ops.push('\n');
    }

    /// Saves the graphics state (`q`).
    pub fn save(&mut self) {
        self.op("q");
    }

    /// Restores the graphics state (`Q`).
    pub fn restore(&mut self) {
        self.op("Q");
    }

    /// Concatenates `m` onto the current transform (`cm`).
    pub fn transform(&mut self, m: Matrix) {
        let text = format!("{} {} {} {} {} {} cm", num(m[0]), num(m[1]), num(m[2]), num(m[3]), num(m[4]), num(m[5]));
        self.op(&text);
    }

    pub fn move_to(&mut self, p: (f64, f64)) {
        let text = format!("{} {} m", num(p.0), num(p.1));
        self.op(&text);
    }

    pub fn line_to(&mut self, p: (f64, f64)) {
        let text = format!("{} {} l", num(p.0), num(p.1));
        self.op(&text);
    }

    pub fn curve_to(&mut self, c1: (f64, f64), c2: (f64, f64), p: (f64, f64)) {
        let text = format!("{} {} {} {} {} {} c", num(c1.0), num(c1.1), num(c2.0), num(c2.1), num(p.0), num(p.1));
        self.op(&text);
    }

    pub fn close(&mut self) {
        self.op("h");
    }

    /// A closed polygon through `points` (nothing for fewer than two).
    pub fn polygon(&mut self, points: &[(f64, f64)]) {
        let Some((first, rest)) = points.split_first() else { return };
        if rest.is_empty() {
            return;
        }
        self.move_to(*first);
        for p in rest {
            self.line_to(*p);
        }
        self.close();
    }

    /// A rectangle path (`re`) with its corner at `(x, y)`.
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64) {
        let text = format!("{} {} {} {} re", num(x), num(y), num(w), num(h));
        self.op(&text);
    }

    /// Fills the current path, nonzero winding rule (`f`).
    pub fn fill(&mut self) {
        self.op("f");
    }

    /// Fills the current path, even-odd rule (`f*`) — a ring from two nested outlines.
    pub fn fill_even_odd(&mut self) {
        self.op("f*");
    }

    /// Intersects the clip with the current path and ends it without painting (`W n`).
    pub fn clip(&mut self) {
        self.op("W n");
    }

    /// Sets the fill colour from 0xRRGGBB (`rg`).
    pub fn fill_rgb(&mut self, rgb: u32) {
        let channel = |shift: u32| num(((rgb >> shift) & 0xFF) as f64 / 255.0);
        let text = format!("{} {} {} rg", channel(16), channel(8), channel(0));
        self.op(&text);
    }

    /// Sets the fill opacity to `alpha` / 255 (`gs` with a graphics state whose `/ca` is it);
    /// it lasts until the graphics state is restored.
    pub fn set_fill_alpha(&mut self, alpha: u8) {
        if !self.fill_alphas.contains(&alpha) {
            self.fill_alphas.push(alpha);
        }
        let text = format!("/GA{alpha} gs");
        self.op(&text);
    }

    /// The page's graphics-state resources (`/ExtGState`), empty when it uses none.
    pub fn ext_gstate_resources(&self) -> String {
        if self.fill_alphas.is_empty() {
            return String::new();
        }
        let states: String =
            self.fill_alphas.iter().map(|a| format!(" /GA{a} << /Type /ExtGState /ca {} >>", num(*a as f64 / 255.0))).collect();
        format!(" /ExtGState <<{states} >>")
    }

    /// Paints `image` into the unit square of the current transform (`Do`).
    pub fn draw_image(&mut self, image: ImageRef) {
        if !self.images.contains(&image) {
            self.images.push(image);
        }
        let text = format!("/{} Do", image.name());
        self.op(&text);
    }

    /// The content stream's bytes.
    pub fn bytes(&self) -> &[u8] {
        self.ops.as_bytes()
    }

    /// The images the page draws, for its resources.
    pub fn images(&self) -> &[ImageRef] {
        &self.images
    }
}

/// Counts the bytes written through it, so object offsets are known without seeking.
struct Counting<W: Write> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for Counting<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes a PDF document to `W` as it is built.
pub struct PdfWriter<W: Write> {
    out: Counting<W>,
    /// Each object's byte offset, by object number − 1 (`None` until written).
    offsets: Vec<Option<u64>>,
    pages: Vec<u32>,
}

impl<W: Write> PdfWriter<W> {
    /// Starts a document: writes the header and reserves the catalog and page tree objects.
    pub fn new(inner: W) -> io::Result<PdfWriter<W>> {
        let mut writer = PdfWriter { out: Counting { inner, written: 0 }, offsets: vec![None, None], pages: Vec::new() };
        // The comment's high bytes mark the file as binary for transfer tools.
        writer.out.write_all(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n")?;
        Ok(writer)
    }

    fn allocate(&mut self) -> u32 {
        self.offsets.push(None);
        self.offsets.len() as u32
    }

    fn begin_object(&mut self, id: u32) -> io::Result<()> {
        self.offsets[id as usize - 1] = Some(self.out.written);
        write!(self.out, "{id} 0 obj\n")
    }

    fn stream_object(&mut self, id: u32, dictionary: &str, data: &[u8]) -> io::Result<()> {
        self.begin_object(id)?;
        write!(self.out, "<< {dictionary} /Length {} >>\nstream\n", data.len())?;
        self.out.write_all(data)?;
        self.out.write_all(b"\nendstream\nendobj\n")
    }

    /// Adds a JPEG as it is (`DCTDecode`). `info` comes from `jpeg_info`; grey and RGB JPEGs
    /// only (CMYK JPEGs need colour inversion rules this writer doesn't handle).
    pub fn add_jpeg(&mut self, bytes: &[u8], info: JpegInfo) -> io::Result<ImageRef> {
        let color_space = match info.components {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, "Only grey and RGB JPEG images can be embedded")),
        };
        let id = self.allocate();
        let dictionary = format!(
            "/Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace {color_space} /BitsPerComponent 8 /Filter /DCTDecode",
            info.size.0, info.size.1
        );
        self.stream_object(id, &dictionary, bytes)?;
        Ok(ImageRef { id, size: info.size })
    }

    /// Adds a PNG's image data losslessly (`FlateDecode` with the PNG predictor).
    pub fn add_png(&mut self, png: &PngData) -> io::Result<ImageRef> {
        let id = self.allocate();
        let (width, height) = png.size;
        let dictionary = format!(
            "/Type /XObject /Subtype /Image /Width {width} /Height {height} /ColorSpace /DeviceRGB /BitsPerComponent 8 \
             /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors 3 /BitsPerComponent 8 /Columns {width} >>"
        );
        self.stream_object(id, &dictionary, &png.idat)?;
        Ok(ImageRef { id, size: png.size })
    }

    /// Adds a page `size_pt` (width, height in points) drawn by `content`.
    pub fn add_page(&mut self, size_pt: (f64, f64), content: &ContentBuilder) -> io::Result<()> {
        let content_id = self.allocate();
        self.stream_object(content_id, "", content.bytes())?;
        let page_id = self.allocate();
        let images: String = content.images().iter().map(|i| format!(" /{} {} 0 R", i.name(), i.id)).collect();
        self.begin_object(page_id)?;
        write!(
            self.out,
            "<< /Type /Page /Parent {PAGES_ID} 0 R /MediaBox [0 0 {} {}] /Resources << /XObject <<{images} >>{} >> /Contents {content_id} 0 R >>\nendobj\n",
            num(size_pt.0),
            num(size_pt.1),
            content.ext_gstate_resources()
        )?;
        self.pages.push(page_id);
        Ok(())
    }

    /// How many pages have been added.
    #[cfg(test)]
    pub fn page_count(&self) -> usize {
        self.pages.len()
    }

    /// Writes the page tree, the catalog, the cross-reference table and the trailer, and hands
    /// back the output.
    pub fn finish(mut self) -> io::Result<W> {
        let kids: String = self.pages.iter().map(|id| format!("{id} 0 R ")).collect();
        self.begin_object(PAGES_ID)?;
        write!(self.out, "<< /Type /Pages /Kids [{}] /Count {} >>\nendobj\n", kids.trim_end(), self.pages.len())?;
        self.begin_object(CATALOG_ID)?;
        write!(self.out, "<< /Type /Catalog /Pages {PAGES_ID} 0 R >>\nendobj\n")?;

        let xref = self.out.written;
        write!(self.out, "xref\n0 {}\n0000000000 65535 f \n", self.offsets.len() + 1)?;
        for offset in &self.offsets {
            // Every reserved object is written by now; a gap would be a bug, so it's marked free.
            match offset {
                Some(offset) => write!(self.out, "{offset:010} 00000 n \n")?,
                None => write!(self.out, "0000000000 65535 f \n")?,
            }
        }
        write!(self.out, "trailer\n<< /Size {} /Root {CATALOG_ID} 0 R >>\nstartxref\n{xref}\n%%EOF\n", self.offsets.len() + 1)?;
        self.out.flush()?;
        Ok(self.out.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny PNG's chunks (no real compressed data needed — only the structure is read).
    fn png(color_type: u8, interlace: u8, idat: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut chunk = |kind: &[u8], data: &[u8]| {
            bytes.extend_from_slice(&(data.len() as u32).to_be_bytes());
            bytes.extend_from_slice(kind);
            bytes.extend_from_slice(data);
            bytes.extend_from_slice(&[0, 0, 0, 0]);
        };
        let mut header = Vec::new();
        header.extend_from_slice(&3u32.to_be_bytes());
        header.extend_from_slice(&2u32.to_be_bytes());
        header.extend_from_slice(&[8, color_type, 0, 0, interlace]);
        chunk(b"IHDR", &header);
        for data in idat {
            chunk(b"IDAT", data);
        }
        chunk(b"IEND", &[]);
        bytes
    }

    #[test]
    fn parse_png_reads_the_size_and_joins_the_idat_chunks() {
        let parsed = parse_png(&png(2, 0, &[b"abc", b"de"])).unwrap();
        assert_eq!(parsed.size, (3, 2));
        assert_eq!(parsed.idat, b"abcde");
    }

    #[test]
    fn parse_png_rejects_anything_but_8_bit_rgb_non_interlaced() {
        assert!(parse_png(&png(6, 0, &[b"x"])).is_err(), "RGBA");
        assert!(parse_png(&png(2, 1, &[b"x"])).is_err(), "interlaced");
        assert!(parse_png(b"not a png").is_err());
        assert!(parse_png(&png(2, 0, &[])).is_err(), "no image data");
    }

    /// A minimal JPEG: SOI, an APP0 segment to skip, then a baseline frame header.
    fn jpeg(components: u8) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00];
        bytes.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 8, 0x01, 0x2C, 0x02, 0x58, components, 0, 0, 0]);
        bytes.extend_from_slice(&[0xFF, 0xD9]);
        bytes
    }

    #[test]
    fn jpeg_info_finds_the_frame_header_past_other_segments() {
        assert_eq!(jpeg_info(&jpeg(3)), Some(JpegInfo { size: (600, 300), components: 3 }));
        assert_eq!(jpeg_info(&jpeg(1)).map(|i| i.components), Some(1));
        assert_eq!(jpeg_info(b"\x89PNG"), None);
    }

    #[test]
    fn numbers_are_compact() {
        assert_eq!(num(1.0), "1");
        assert_eq!(num(2.5), "2.5");
        assert_eq!(num(0.123456), "0.1235");
        assert_eq!(num(-0.00001), "0");
        assert_eq!(num(f64::NAN), "0");
    }

    #[test]
    fn content_builder_writes_pdf_operators() {
        let mut c = ContentBuilder::new();
        c.save();
        c.fill_rgb(0xFF8000);
        c.polygon(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.5)]);
        c.fill_even_odd();
        c.transform([1.0, 0.0, 0.0, -1.0, 0.0, 842.0]);
        c.restore();
        let text = String::from_utf8(c.bytes().to_vec()).unwrap();
        assert_eq!(text, "q\n1 0.502 0 rg\n0 0 m\n10 0 l\n10 5.5 l\nh\nf*\n1 0 0 -1 0 842 cm\nQ\n");
    }

    #[test]
    fn a_document_has_a_valid_cross_reference_table() {
        let mut pdf = PdfWriter::new(Vec::new()).unwrap();
        let image = pdf.add_jpeg(&jpeg(3), jpeg_info(&jpeg(3)).unwrap()).unwrap();
        let mut c = ContentBuilder::new();
        c.draw_image(image);
        pdf.add_page((595.0, 842.0), &c).unwrap();
        pdf.add_page((595.0, 842.0), &ContentBuilder::new()).unwrap();
        assert_eq!(pdf.page_count(), 2);
        let bytes = pdf.finish().unwrap();
        let text = String::from_utf8_lossy(&bytes).to_string();

        assert!(text.starts_with("%PDF-1.4\n"));
        assert!(text.trim_end().ends_with("%%EOF"));
        assert!(text.contains("/Count 2"));
        assert!(text.contains(&format!("/{} {} 0 R", image.name(), image.id)));

        // Every in-use xref entry points exactly at its "N 0 obj".
        let xref_at: usize = text.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        // Offsets count bytes, so the table is read from the raw bytes (the header's binary
        // marker isn't UTF-8, so `text` is longer than `bytes`).
        let table = std::str::from_utf8(&bytes[xref_at..]).unwrap();
        assert!(table.starts_with("xref\n"));
        let entries: Vec<&str> = table.lines().skip(3).take_while(|l| !l.starts_with("trailer")).collect();
        assert_eq!(entries.len(), 7, "catalog, pages, image, 2 × (content + page)");
        for (i, entry) in entries.iter().enumerate() {
            let offset: usize = entry[..10].parse().unwrap();
            assert!(entry.ends_with(" n "), "object {} is written", i + 1);
            assert!(bytes[offset..].starts_with(format!("{} 0 obj", i + 1).as_bytes()), "object {} offset", i + 1);
        }
    }

    #[test]
    fn fill_opacity_is_a_graphics_state_in_the_page_resources() {
        let mut c = ContentBuilder::new();
        c.set_fill_alpha(128);
        c.set_fill_alpha(128);
        assert_eq!(String::from_utf8(c.bytes().to_vec()).unwrap(), "/GA128 gs\n/GA128 gs\n");
        assert_eq!(c.ext_gstate_resources(), " /ExtGState << /GA128 << /Type /ExtGState /ca 0.502 >> >>");

        let mut pdf = PdfWriter::new(Vec::new()).unwrap();
        pdf.add_page((595.0, 842.0), &c).unwrap();
        let text = String::from_utf8_lossy(&pdf.finish().unwrap()).to_string();
        assert!(text.contains("/Resources << /XObject << >> /ExtGState << /GA128 << /Type /ExtGState /ca 0.502 >> >> >>"));
    }

    #[test]
    fn a_page_without_opacity_has_no_graphics_states() {
        assert_eq!(ContentBuilder::new().ext_gstate_resources(), "");
        let mut pdf = PdfWriter::new(Vec::new()).unwrap();
        pdf.add_page((595.0, 842.0), &ContentBuilder::new()).unwrap();
        assert!(!String::from_utf8_lossy(&pdf.finish().unwrap()).contains("ExtGState"));
    }

    #[test]
    fn cmyk_jpegs_are_refused() {
        let mut pdf = PdfWriter::new(Vec::new()).unwrap();
        assert!(pdf.add_jpeg(&jpeg(4), jpeg_info(&jpeg(4)).unwrap()).is_err());
    }
}
