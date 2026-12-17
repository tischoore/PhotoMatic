//! Exporting an album to PDF: the export options, which design/photos/text each physical page
//! shows, the geometry that places them on a PDF page, and the export run itself.
//!
//! The planning and geometry (`plan_pages`, `page_matrix`, `image_matrix`, `text_matrix`,
//! `target_pixels`, ...) are pure and unit-tested; `export_album` ties them to the WIC image
//! pipeline (`export::prepare_album_photo`), GDI text outlines (`text_outline`) and the PDF
//! writer (`pdf`).
//!
//! Every page is drawn as the Album canvas draws it in Album mode — photos cropped into their
//! (rotated, rounded) areas, borders over them, text areas on top — without the on-screen guides
//! (safe margins, area outlines and letters, page numbers). A spread design is drawn whole on
//! both of its pages, shifted by a page width on the right-hand one; the page box cuts it.

use std::collections::HashMap;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::album_designs::{self, DesignKind, Geom, Point, Radii};
use crate::album_layout;
use crate::album_text;
use crate::db::models::{AlbumRecord, AreaPhotoRecord, DesignAreaRecord, DesignRecord, ImageRecord, TextAreaRecord};
use crate::export::{self, PreparedPhoto};
use crate::pdf::{self, ContentBuilder, Matrix, PdfWriter};

// ---- Options ----

/// The Export dialog's Resolution choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    /// Original pictures: an unedited JPEG is embedded as it is, anything else as lossless PNG.
    High,
    /// JPEG at 90 %, at most 300 DPI at the printed size.
    Medium,
    /// JPEG at 75 %, at most 150 DPI at the printed size.
    #[default]
    Low,
}

impl Quality {
    /// The JPEG quality (0–1) pictures are re-encoded at, or `None` for High (lossless).
    pub fn jpeg_quality(self) -> Option<f32> {
        match self {
            Quality::High => None,
            Quality::Medium => Some(0.90),
            Quality::Low => Some(0.75),
        }
    }

    /// The highest pixel density (dots per inch, at the picture's printed size) pictures are
    /// scaled down to, or `None` for High (never scaled).
    pub fn max_dpi(self) -> Option<f64> {
        match self {
            Quality::High => None,
            Quality::Medium => Some(300.0),
            Quality::Low => Some(150.0),
        }
    }
}

/// What the Export dialog hands to the export run.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumExportOptions {
    pub output: PathBuf,
    pub quality: Quality,
    /// The PDF's paper size (width, height) in mm: the album's own page size, or a larger or
    /// smaller one with the same aspect ratio (the album is scaled to it, never stretched).
    pub page_mm: (f64, f64),
}

// ---- Output paper size ----

/// How far (relative) a paper's aspect ratio may differ from the album's and still count as the
/// same: ISO sizes are rounded to whole mm, so C10 (28 × 40) is 1 % off A4 (210 × 297), while
/// Executive is 2.3 % and Letter 9 % off.
pub const ASPECT_TOLERANCE: f64 = 0.015;

/// What marks the album's own paper in the Paper size combo.
pub const ALBUM_SIZE_SUFFIX: &str = "\u{2014} album size";

/// The Paper size combo's last entry, which unlocks the Width and Height boxes.
pub const CUSTOM_PAPER_LABEL: &str = "Custom";

/// The smallest and largest Custom paper side, in mm.
pub const CUSTOM_SIZE_RANGE_MM: (f64, f64) = (10.0, 5000.0);

/// Whether `size` has `album_mm`'s aspect ratio (within `ASPECT_TOLERANCE`).
pub fn same_aspect(album_mm: (f64, f64), size: (f64, f64)) -> bool {
    if album_mm.0 <= 0.0 || album_mm.1 <= 0.0 || size.0 <= 0.0 || size.1 <= 0.0 {
        return false;
    }
    let (album, other) = (album_mm.0 / album_mm.1, size.0 / size.1);
    ((other - album) / album).abs() <= ASPECT_TOLERANCE
}

/// The paper sizes an album `album_mm` big can be exported to: every one of `papers` (from the
/// central settings database, `album_layout::paper_choices`) with the album's aspect ratio,
/// turned to the album's orientation, as (paper, (width, height) mm), in list order.
pub fn matching_paper_sizes(album_mm: (f64, f64), papers: &[album_layout::PaperChoice]) -> Vec<(album_layout::PaperChoice, (f64, f64))> {
    let orientation = if album_mm.0 > album_mm.1 { album_layout::Orientation::Landscape } else { album_layout::Orientation::Portrait };
    papers
        .iter()
        .map(|paper| (paper.clone(), album_layout::oriented(album_layout::portrait_mm(&paper.paper), orientation)))
        .filter(|(_, size)| same_aspect(album_mm, *size))
        .collect()
}

/// The Export dialog's text for a paper `size_mm` big (in the album's orientation), e.g.
/// "A3 (297 × 420 mm)".
pub fn paper_choice_label(paper: &album_layout::PaperChoice, size_mm: (f64, f64)) -> String {
    format!("{} ({} × {} mm)", paper.paper.name, format_mm(size_mm.0), format_mm(size_mm.1))
}

/// A length in mm for the dialog: at most one decimal, none when it is whole.
pub fn format_mm(mm: f64) -> String {
    let rounded = (mm * 10.0).round() / 10.0;
    if rounded.fract() == 0.0 { format!("{rounded:.0}") } else { format!("{rounded:.1}") }
}

/// The Height that goes with Custom `width_mm` on an album `album_mm` big.
pub fn locked_height(width_mm: f64, album_mm: (f64, f64)) -> f64 {
    width_mm * album_mm.1 / album_mm.0
}

/// The Width that goes with Custom `height_mm` on an album `album_mm` big.
pub fn locked_width(height_mm: f64, album_mm: (f64, f64)) -> f64 {
    height_mm * album_mm.0 / album_mm.1
}

/// Parses a Custom Width or Height box: a number of mm (`.` or `,` as the decimal separator)
/// within `CUSTOM_SIZE_RANGE_MM`.
pub fn parse_custom_size(text: &str) -> Result<f64, String> {
    let (min, max) = CUSTOM_SIZE_RANGE_MM;
    let message = || format!("Please enter a paper size between {} and {} mm.", format_mm(min), format_mm(max));
    let value: f64 = text.trim().replace(',', ".").parse().map_err(|_| message())?;
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(message())
    }
}

/// The factor the album's pages are scaled by to fill paper `target_mm`: the largest that fits,
/// so nothing is ever stretched or cut off.
pub fn output_scale(album_mm: (f64, f64), target_mm: (f64, f64)) -> f64 {
    (target_mm.0 / album_mm.0).min(target_mm.1 / album_mm.1)
}

/// Where (mm from the paper's top-left) the scaled page starts, centred on paper `target_mm`:
/// only a rounded ISO size leaves a gap at all, and then a fraction of a mm.
pub fn content_offset_mm(album_mm: (f64, f64), target_mm: (f64, f64), scale: f64) -> (f64, f64) {
    ((target_mm.0 - album_mm.0 * scale) / 2.0, (target_mm.1 - album_mm.1 * scale) / 2.0)
}

/// The Export dialog's scale line, e.g. "Scale: 141%".
pub fn scale_label(album_mm: (f64, f64), target_mm: (f64, f64)) -> String {
    format!("Scale: {:.0}%", output_scale(album_mm, target_mm) * 100.0)
}

/// The only file type the export writes, for now.
pub const PDF_EXTENSION: &str = "pdf";

/// Validates the Export dialog's file box: it must name a file; a name without an extension
/// gets `.pdf`, and any extension other than `.pdf` (in any case) is refused.
pub fn validate_output_path(text: &str) -> Result<PathBuf, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Please choose a file to export to.".to_string());
    }
    let path = PathBuf::from(text);
    if path.file_name().is_none() || text.ends_with(['\\', '/']) {
        return Err("Please choose a file to export to.".to_string());
    }
    match path.extension().and_then(|e| e.to_str()) {
        None => Ok(path.with_extension(PDF_EXTENSION)),
        Some(ext) if ext.eq_ignore_ascii_case(PDF_EXTENSION) => Ok(path),
        Some(_) => Err("Only PDF files are supported. Please choose a file name ending in .pdf.".to_string()),
    }
}

/// The file the Export dialog suggests: `<album name>.pdf` in `dir`, with characters Windows
/// doesn't allow in file names replaced by `_` (an empty name becomes "Album").
pub fn default_output_path(dir: &Path, album_name: &str) -> PathBuf {
    let cleaned: String = album_name
        .trim()
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_end_matches(['.', ' ']);
    let stem = if cleaned.is_empty() { "Album" } else { cleaned };
    dir.join(format!("{stem}.{PDF_EXTENSION}"))
}

/// Where the export writes while it runs; renamed to `output` only once the PDF is complete,
/// so a cancelled or failed export never leaves a half-written PDF behind.
pub fn partial_path(output: &Path) -> PathBuf {
    let mut name = output.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".part");
    output.with_file_name(name)
}

// ---- What the export works from ----

/// Everything the export needs, read from the database on the UI thread and handed to the
/// worker thread (plain data, no connection).
#[derive(Debug, Clone)]
pub struct AlbumSnapshot {
    pub album: AlbumRecord,
    pub designs: Vec<DesignRecord>,
    /// `(first_page, design_id)`, as `db::ProjectDb::spread_designs`.
    pub selections: Vec<(i64, i64)>,
    /// Every photo area of every design of the album.
    pub areas: Vec<DesignAreaRecord>,
    pub photos: Vec<AreaPhotoRecord>,
    /// The placed photos' image rows, by key.
    pub images: HashMap<String, ImageRecord>,
    pub text_areas: Vec<TextAreaRecord>,
    /// The project's source directory, which image paths are relative to.
    pub source_dir: PathBuf,
}

/// Reads everything the export needs for `album` from `db` — shared by the Album window's
/// canvas menus and the Library tree's album menu, so both export the album as saved.
pub fn load_snapshot(db: &crate::db::ProjectDb, album: &AlbumRecord, source_dir: &Path) -> Result<AlbumSnapshot, crate::db::DbError> {
    let photos = db.area_photos(album.id)?;
    let keys: Vec<String> = photos.iter().map(|p| p.image_key.clone()).collect();
    Ok(AlbumSnapshot {
        images: db.list_images_by_keys(&keys)?.into_iter().map(|i| (i.key.clone(), i)).collect(),
        designs: db.list_designs(album.id)?,
        selections: db.spread_designs(album.id)?,
        areas: db.list_album_areas(album.id)?,
        text_areas: db.list_text_areas(album.id)?,
        photos,
        album: album.clone(),
        source_dir: source_dir.to_path_buf(),
    })
}

/// One physical page of the PDF.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PagePlan {
    /// Its page number (1-based).
    pub page: i64,
    /// The first page of the page/spread it belongs to — what photos and text areas are keyed by.
    pub first_page: i64,
    /// How far into the design (mm) this page starts: a page width for the right-hand page of a
    /// spread design, else 0.
    pub x_offset_mm: f64,
    /// The design the page/spread uses, if it has one.
    pub design_id: Option<i64>,
}

/// One `PagePlan` per page of `album`, in order.
pub fn plan_pages(album: &AlbumRecord, selections: &[(i64, i64)], designs: &[DesignRecord]) -> Vec<PagePlan> {
    let page_mm = album_layout::album_page_mm(album);
    (1..=album.page_count.max(0))
        .map(|page| {
            let index = album_layout::spread_index_for_page(page, album.page_count, album.double_sided);
            let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
            let kind = album_designs::kind_for(spread, album.double_sided);
            let first_page = album_layout::first_page(spread);
            let design_id = album_designs::selected_design(first_page, kind, selections, designs).map(|d| d.id);
            let right_of_spread = kind == DesignKind::Spread && spread.right == Some(page);
            PagePlan { page, first_page, x_offset_mm: if right_of_spread { page_mm.0 } else { 0.0 }, design_id }
        })
        .collect()
}

/// The photo areas of design `design_id`, in paint order (furthest back first).
pub fn design_areas(areas: &[DesignAreaRecord], design_id: Option<i64>) -> Vec<DesignAreaRecord> {
    let Some(id) = design_id else { return Vec::new() };
    let own: Vec<DesignAreaRecord> = areas.iter().filter(|a| a.design_id == id).cloned().collect();
    album_designs::paint_order(&own).into_iter().cloned().collect()
}

/// The photos placed on `plan`'s page/spread, with their areas, in paint order. Only these
/// count as the page's pictures (the second progress bar).
pub fn placed_photos<'a>(plan: &PagePlan, areas: &'a [DesignAreaRecord], photos: &'a [AreaPhotoRecord]) -> Vec<(&'a DesignAreaRecord, &'a AreaPhotoRecord)> {
    areas.iter().filter_map(|a| album_designs::photo_for(photos, plan.first_page, a.id).map(|p| (a, p))).collect()
}

/// `area`'s corner radii as the canvas draws them: square where it touches another of the
/// design's `areas` (the same rule as `album_view`'s `design_radii`).
pub fn area_radii(areas: &[DesignAreaRecord], area: &DesignAreaRecord) -> Radii {
    let others: Vec<Geom> = areas.iter().filter(|a| a.id != area.id).map(album_designs::geom).collect();
    album_designs::corner_radii(&album_designs::geom(area), area.corner_radius_mm, &others)
}

// ---- Geometry ----

/// Points (1/72 inch) per mm.
pub const PT_PER_MM: f64 = 72.0 / 25.4;

/// A page `page_mm` big, in points.
pub fn page_size_pt(page_mm: (f64, f64)) -> (f64, f64) {
    (page_mm.0 * PT_PER_MM, page_mm.1 * PT_PER_MM)
}

/// The transform from design mm (origin top-left, y down) to PDF points (origin bottom-left,
/// y up) for a paper `paper_mm` big showing the page that starts `x_offset_mm` into the design,
/// scaled by `scale` and placed `offset_mm` from the paper's top-left (`content_offset_mm`).
pub fn page_matrix(paper_mm: (f64, f64), x_offset_mm: f64, scale: f64, offset_mm: (f64, f64)) -> Matrix {
    let k = PT_PER_MM * scale;
    [k, 0.0, 0.0, -k, (offset_mm.0 - x_offset_mm * scale) * PT_PER_MM, (paper_mm.1 - offset_mm.1) * PT_PER_MM]
}

/// Applies `m` to point `p`.
#[cfg(test)]
pub fn apply(m: Matrix, p: Point) -> Point {
    (m[0] * p.0 + m[2] * p.1 + m[4], m[1] * p.0 + m[3] * p.1 + m[5])
}

/// The transform (in design mm) that paints an `image`-pixel image so its `crop` (x, y, width,
/// height in image pixels) lands exactly on `corners` — the area's top-left, top-right and
/// bottom-left corners (`album_designs::placed_corners`). PDF paints an image into the unit
/// square with its top row at y = 1, which the matrix accounts for.
pub fn image_matrix(corners: [Point; 3], crop: (f64, f64, f64, f64), image: (u32, u32)) -> Matrix {
    let [tl, tr, bl] = corners;
    let (sx, sy, sw, sh) = crop;
    let (iw, ih) = (image.0.max(1) as f64, image.1.max(1) as f64);
    let (sw, sh) = (sw.max(1e-9), sh.max(1e-9));
    let a = (tr.0 - tl.0, tr.1 - tl.1);
    let b = (bl.0 - tl.0, bl.1 - tl.1);
    let (ku, kv) = (iw / sw, -ih / sh);
    let (ea, eb) = (-sx / sw, (ih - sy) / sh);
    [a.0 * ku, a.1 * ku, b.0 * kv, b.1 * kv, tl.0 + a.0 * ea + b.0 * eb, tl.1 + a.1 * ea + b.1 * eb]
}

/// The transform from a text area's own frame (mm from its unrotated top-left, y down) to
/// design mm: turned about its centre as `Geom::corners` turns it.
pub fn text_matrix(g: &Geom) -> Matrix {
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    let (hw, hh) = (g.size.0 / 2.0, g.size.1 / 2.0);
    [cos, sin, -sin, cos, g.center.0 - hw * cos + hh * sin, g.center.1 - hw * sin - hh * cos]
}

/// The pixel size to store a `crop_px`-pixel picture at when it is printed `area_mm` big, at
/// most `max_dpi` dots per inch: scaled down to fit, never up (`None` keeps it as it is).
pub fn target_pixels(crop_px: (u32, u32), area_mm: (f64, f64), max_dpi: Option<f64>) -> (u32, u32) {
    let Some(dpi) = max_dpi else { return crop_px };
    let (w, h) = (crop_px.0.max(1) as f64, crop_px.1.max(1) as f64);
    let (max_w, max_h) = (area_mm.0 / 25.4 * dpi, area_mm.1 / 25.4 * dpi);
    let scale = (max_w / w).min(max_h / h).min(1.0);
    if !(scale > 0.0) {
        return crop_px;
    }
    (((w * scale).round() as u32).max(1), ((h * scale).round() as u32).max(1))
}

// ---- Progress and outcome ----

/// Where the export is: page `page` of `pages`, picture `picture` of that page's `pictures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExportProgress {
    pub page: usize,
    pub pages: usize,
    pub picture: usize,
    pub pictures: usize,
}

/// The progress window's two lines, e.g. "Page 3 of 24" and "Picture 2 of 5".
pub fn progress_labels(p: &ExportProgress) -> (String, String) {
    let pictures = if p.pictures == 0 { "No pictures on this page".to_string() } else { format!("Picture {} of {}", p.picture, p.pictures) };
    (format!("Page {} of {}", p.page, p.pages), pictures)
}

/// How an export ended.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct AlbumExportOutcome {
    pub pages_written: usize,
    pub total_pages: usize,
    pub cancelled: bool,
    /// Pictures that couldn't be exported (left empty in the PDF), and any error that stopped
    /// the export altogether.
    pub errors: Vec<String>,
    /// Set when the PDF couldn't be written at all (nothing was saved).
    pub failed: bool,
}

/// The message shown after an export that was cancelled, failed or skipped pictures; a clean
/// export stays silent, as the collection export does.
pub fn summary_message(outcome: &AlbumExportOutcome) -> String {
    let mut message = if outcome.cancelled {
        format!("Export cancelled after {} of {} pages. No file was saved.", outcome.pages_written, outcome.total_pages)
    } else if outcome.failed {
        "The album could not be exported. No file was saved.".to_string()
    } else {
        format!("Exported {} of {} pages.", outcome.pages_written, outcome.total_pages)
    };
    if !outcome.errors.is_empty() {
        message.push_str(if outcome.failed { "\n\n" } else { "\n\nThe following pictures could not be exported:\n" });
        message.push_str(&outcome.errors.join("\n"));
    }
    message
}

// ---- Text as outlines ----

/// One step of a vector path, in mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathOp {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
    Close,
}

/// Adds `ops` to `c`'s current path.
pub fn write_path(c: &mut ContentBuilder, ops: &[PathOp]) {
    for op in ops {
        match *op {
            PathOp::Move(p) => c.move_to(p),
            PathOp::Line(p) => c.line_to(p),
            PathOp::Curve(a, b, p) => c.curve_to(a, b, p),
            PathOp::Close => c.close(),
        }
    }
}

/// Converts a GDI path (`GetPath`'s points and point types) into `PathOp`s, dividing every
/// coordinate by `scale` (GDI units per mm).
pub fn path_ops(points: &[(i32, i32)], types: &[u8], scale: f64) -> Vec<PathOp> {
    use winapi::um::wingdi::{PT_BEZIERTO, PT_CLOSEFIGURE, PT_LINETO, PT_MOVETO};
    let mm = |i: usize| (points[i].0 as f64 / scale, points[i].1 as f64 / scale);
    let mut ops = Vec::with_capacity(points.len());
    let mut i = 0;
    while i < points.len().min(types.len()) {
        let kind = types[i] as u32 & !PT_CLOSEFIGURE;
        let last = match kind {
            PT_MOVETO => {
                ops.push(PathOp::Move(mm(i)));
                i
            }
            PT_LINETO => {
                ops.push(PathOp::Line(mm(i)));
                i
            }
            PT_BEZIERTO if i + 2 < points.len() => {
                ops.push(PathOp::Curve(mm(i), mm(i + 1), mm(i + 2)));
                i + 2
            }
            _ => break,
        };
        if types[last] as u32 & PT_CLOSEFIGURE != 0 {
            ops.push(PathOp::Close);
        }
        i = last + 1;
    }
    ops
}

/// GDI units per mm text outlines are made at: fine enough that rounding to whole units
/// (1/50 mm) never shows.
const TEXT_UNITS_PER_MM: f64 = 50.0;

/// `area`'s text as vector outlines in its own frame (mm from its unrotated top-left), laid
/// out exactly as the canvas lays it out (`DrawTextW` with the same flags, in the same font).
/// Done with a GDI path, so any installed outline font and any character works, and nothing
/// needs embedding in the PDF. An underlined font's underline comes with the path. The text is
/// laid out inside the area's margin (`album_text::text_box_mm`).
pub fn text_outline(area: &TextAreaRecord) -> Vec<PathOp> {
    use winapi::um::wingdi::{BeginPath, CreateCompatibleDC, DeleteDC, DeleteObject, EndPath, GetPath, SelectObject, SetBkMode, TRANSPARENT};
    if area.text.is_empty() {
        return Vec::new();
    }
    let g = album_text::text_geom(area);
    let wide: Vec<u16> = album_text::to_edit_text(&area.text).encode_utf16().collect();
    let flags = album_text::draw_text_flags(album_text::TextAlign::from_key(&area.align));
    unsafe {
        let dc = CreateCompatibleDC(std::ptr::null_mut());
        if dc.is_null() {
            return Vec::new();
        }
        let font = album_text::create_font(area, TEXT_UNITS_PER_MM);
        let old_font = SelectObject(dc, font as _);
        SetBkMode(dc, TRANSPARENT as i32);
        let (left, top, width, height) = album_text::text_box_mm(&album_text::with_text_geom(area, g));
        let units = |mm: f64| (mm * TEXT_UNITS_PER_MM).round() as i32;
        let mut rect = winapi::shared::windef::RECT { left: units(left), top: units(top), right: units(left + width), bottom: units(top + height) };
        BeginPath(dc);
        winapi::um::winuser::DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut rect, flags);
        EndPath(dc);
        let count = GetPath(dc, std::ptr::null_mut(), std::ptr::null_mut(), 0);
        let mut ops = Vec::new();
        if count > 0 {
            let mut points = vec![winapi::shared::windef::POINT { x: 0, y: 0 }; count as usize];
            let mut types = vec![0u8; count as usize];
            let got = GetPath(dc, points.as_mut_ptr(), types.as_mut_ptr(), count);
            if got > 0 {
                let points: Vec<(i32, i32)> = points[..got as usize].iter().map(|p| (p.x, p.y)).collect();
                ops = path_ops(&points, &types[..got as usize], TEXT_UNITS_PER_MM);
            }
        }
        SelectObject(dc, old_font);
        DeleteObject(font as _);
        DeleteDC(dc);
        ops
    }
}

// ---- The export run ----

/// Draws text area `area` (its outline already made by `text_outline`) onto a page whose
/// content is in design mm: turned with the area, its background (if any) filling the whole
/// area at its opacity, then the text clipped to the area (as the canvas clips it), in its
/// colour.
fn draw_text(c: &mut ContentBuilder, area: &TextAreaRecord, outline: &[PathOp]) {
    let background = album_text::has_background(area);
    if outline.is_empty() && !background {
        return;
    }
    let g = album_text::text_geom(area);
    c.save();
    c.transform(text_matrix(&g));
    if background {
        c.save();
        if area.background_alpha < 255 {
            c.set_fill_alpha(area.background_alpha);
        }
        c.fill_rgb(area.background_color);
        c.rect(0.0, 0.0, g.size.0, g.size.1);
        c.fill();
        c.restore();
    }
    if outline.is_empty() {
        c.restore();
        return;
    }
    c.rect(0.0, 0.0, g.size.0, g.size.1);
    c.clip();
    c.fill_rgb(area.color);
    write_path(c, outline);
    c.fill();
    c.restore();
}

/// Draws `area`'s border (if any) in its colour, centred on its edge.
fn draw_border(c: &mut ContentBuilder, area: &DesignAreaRecord, radii: Radii) {
    let Some((outer, inner)) = album_designs::border_rings(&album_designs::geom(area), radii, area.border_width_mm) else { return };
    c.save();
    c.fill_rgb(area.border_color);
    c.polygon(&outer);
    if let Some(inner) = inner {
        c.polygon(&inner);
    }
    c.fill_even_odd();
    c.restore();
}

/// Adds a prepared photo to the PDF; returns it with the part of it (image pixels) that fills
/// its area.
fn embed_photo<W: std::io::Write>(pdf: &mut PdfWriter<W>, photo: PreparedPhoto) -> Result<(pdf::ImageRef, (f64, f64, f64, f64)), String> {
    match photo {
        PreparedPhoto::Jpeg { bytes, info, crop } => Ok((pdf.add_jpeg(&bytes, info).map_err(|e| e.to_string())?, crop)),
        PreparedPhoto::Png { bytes } => {
            let png = pdf::parse_png(&bytes)?;
            let size = png.size;
            let image = pdf.add_png(&png).map_err(|e| e.to_string())?;
            Ok((image, (0.0, 0.0, size.0 as f64, size.1 as f64)))
        }
    }
}

/// Exports `snapshot`'s album as a PDF to `options.output`, page by page, reporting progress
/// through `progress` and stopping (between pictures) once `cancel` is set. Runs on a worker
/// thread with COM initialized (for WIC). The PDF is written to `partial_path(output)` and only
/// renamed into place once complete; a cancelled or failed export removes it.
pub fn export_album(
    snapshot: &AlbumSnapshot,
    options: &AlbumExportOptions,
    progress: &dyn Fn(ExportProgress),
    cancel: &AtomicBool,
) -> AlbumExportOutcome {
    let plans = plan_pages(&snapshot.album, &snapshot.selections, &snapshot.designs);
    let mut outcome = AlbumExportOutcome { total_pages: plans.len(), ..Default::default() };
    let partial = partial_path(&options.output);

    let result = write_pdf(snapshot, options, &plans, &partial, progress, cancel, &mut outcome);
    match result {
        Ok(()) if !outcome.cancelled => {
            if let Err(err) = std::fs::rename(&partial, &options.output) {
                outcome.failed = true;
                outcome.errors.insert(0, format!("Could not save {}: {err}", options.output.display()));
                let _ = std::fs::remove_file(&partial);
            }
        }
        Ok(()) => {
            let _ = std::fs::remove_file(&partial);
        }
        Err(err) => {
            outcome.failed = true;
            outcome.errors.insert(0, err);
            let _ = std::fs::remove_file(&partial);
        }
    }
    outcome
}

fn write_pdf(
    snapshot: &AlbumSnapshot,
    options: &AlbumExportOptions,
    plans: &[PagePlan],
    partial: &Path,
    progress: &dyn Fn(ExportProgress),
    cancel: &AtomicBool,
    outcome: &mut AlbumExportOutcome,
) -> Result<(), String> {
    let file = std::fs::File::create(partial).map_err(|e| format!("Could not create {}: {e}", partial.display()))?;
    let mut pdf = PdfWriter::new(BufWriter::new(file)).map_err(|e| e.to_string())?;
    let decoder = native_windows_gui::ImageDecoder::new().map_err(|e| format!("Could not start the image decoder: {e}"))?;
    let page_mm = album_layout::album_page_mm(&snapshot.album);
    let paper_mm = options.page_mm;
    let scale = output_scale(page_mm, paper_mm);
    let offset = content_offset_mm(page_mm, paper_mm, scale);

    for (index, plan) in plans.iter().enumerate() {
        let areas = design_areas(&snapshot.areas, plan.design_id);
        let placed = placed_photos(plan, &areas, &snapshot.photos);
        let mut state = ExportProgress { page: index + 1, pages: plans.len(), picture: 0, pictures: placed.len() };
        progress(state);
        if cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            return Ok(());
        }

        let mut c = ContentBuilder::new();
        c.save();
        c.transform(page_matrix(paper_mm, plan.x_offset_mm, scale, offset));
        for area in &areas {
            let radii = area_radii(&areas, area);
            let g = album_designs::geom(area);
            if let Some(photo) = album_designs::photo_for(&snapshot.photos, plan.first_page, area.id) {
                if cancel.load(Ordering::Relaxed) {
                    outcome.cancelled = true;
                    return Ok(());
                }
                let name = snapshot.images.get(&photo.image_key).map(|r| r.path.clone()).unwrap_or_else(|| photo.image_key.clone());
                let embedded = match snapshot.images.get(&photo.image_key) {
                    None => Err("The picture is no longer in the project".to_string()),
                    Some(record) => {
                        let src = crate::explorer::resolve_path(&snapshot.source_dir, &record.path);
                        // The printed size, so the resolution cap holds on larger paper too.
                        let printed_mm = (g.size.0 * scale, g.size.1 * scale);
                        export::prepare_album_photo(&decoder, &src, record, printed_mm, album_designs::photo_crop(photo), options.quality)
                            .and_then(|prepared| embed_photo(&mut pdf, prepared))
                    }
                };
                match embedded {
                    Ok((image, crop)) => {
                        c.save();
                        c.polygon(&album_designs::rounded_outline(&g, radii));
                        c.clip();
                        c.transform(image_matrix(album_designs::placed_corners(&g), crop, image.size));
                        c.draw_image(image);
                        c.restore();
                    }
                    Err(err) => outcome.errors.push(format!("Page {}: {name}: {err}", plan.page)),
                }
                state.picture += 1;
                progress(state);
            }
        }
        // Borders over every photo: each is centred on its area's edge, so its outside half
        // lies over a touching neighbour's photo.
        for area in &areas {
            draw_border(&mut c, area, area_radii(&areas, area));
        }
        for text in album_text::text_on_page(&snapshot.text_areas, plan.first_page) {
            draw_text(&mut c, text, &text_outline(text));
        }
        c.restore();
        pdf.add_page(page_size_pt(paper_mm), &c).map_err(|e| format!("Could not write page {}: {e}", plan.page))?;
        outcome.pages_written += 1;
    }

    pdf.finish().map_err(|e| format!("Could not finish the PDF: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(page_count: i64, double_sided: bool) -> AlbumRecord {
        AlbumRecord {
            id: 1,
            guid: String::new(),
            collection_id: 1,
            name: "Trip".to_string(),
            paper_size: "A4".to_string(),
            orientation: "portrait".to_string(),
            margin_mm: 10.0,
            page_count,
            page_limit: None,
            double_sided,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
            paper: None,
        }
    }

    fn design(id: i64, kind: DesignKind) -> DesignRecord {
        DesignRecord { id, album_id: 1, kind: kind.key().to_string(), ..Default::default() }
    }

    fn area(id: i64, design_id: i64, center: Point, size: (f64, f64), layer: i64) -> DesignAreaRecord {
        DesignAreaRecord {
            id,
            guid: String::new(),
            design_id,
            center_x_mm: center.0,
            center_y_mm: center.1,
            width_mm: size.0,
            height_mm: size.1,
            rotation_deg: 0.0,
            layer,
            letter_order: 0,
            corner_radius_mm: 5.0,
            border_width_mm: 0.0,
            border_color: 0,
        }
    }

    fn photo(first_page: i64, area_id: i64) -> AreaPhotoRecord {
        AreaPhotoRecord { first_page, area_id, image_key: format!("k{area_id}"), crop_zoom: 1.0, crop_x: 0.5, crop_y: 0.5 }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    #[test]
    fn quality_levels_map_to_jpeg_quality_and_resolution() {
        assert_eq!(Quality::default(), Quality::Low);
        assert_eq!((Quality::Low.jpeg_quality(), Quality::Low.max_dpi()), (Some(0.75), Some(150.0)));
        assert_eq!((Quality::Medium.jpeg_quality(), Quality::Medium.max_dpi()), (Some(0.90), Some(300.0)));
        assert_eq!((Quality::High.jpeg_quality(), Quality::High.max_dpi()), (None, None));
    }

    #[test]
    fn output_path_must_be_a_pdf_file() {
        assert!(validate_output_path("   ").is_err());
        assert!(validate_output_path("C:\\out\\").is_err());
        assert!(validate_output_path("C:\\out\\album.docx").is_err());
        assert_eq!(validate_output_path(" C:\\out\\album.PDF ").unwrap(), PathBuf::from("C:\\out\\album.PDF"));
        assert_eq!(validate_output_path("C:\\out\\album").unwrap(), PathBuf::from("C:\\out\\album.pdf"));
    }

    #[test]
    fn the_suggested_file_is_the_album_name_made_safe() {
        assert_eq!(default_output_path(Path::new("C:\\p"), "Summer: 2026?"), PathBuf::from("C:\\p\\Summer_ 2026_.pdf"));
        assert_eq!(default_output_path(Path::new("C:\\p"), "  "), PathBuf::from("C:\\p\\Album.pdf"));
    }

    #[test]
    fn the_partial_file_sits_beside_the_output() {
        assert_eq!(partial_path(Path::new("C:\\out\\a.pdf")), PathBuf::from("C:\\out\\a.pdf.part"));
    }

    #[test]
    fn a_single_sided_album_has_one_page_design_per_page() {
        let designs = [design(7, DesignKind::Page)];
        let plans = plan_pages(&album(3, false), &[(1, 7), (3, 7)], &designs);
        assert_eq!(plans.len(), 3);
        assert_eq!(plans.iter().map(|p| (p.page, p.first_page, p.design_id)).collect::<Vec<_>>(), [(1, 1, Some(7)), (2, 2, None), (3, 3, Some(7))]);
        assert!(plans.iter().all(|p| p.x_offset_mm == 0.0));
    }

    #[test]
    fn a_spread_design_covers_both_facing_pages_shifted_on_the_right() {
        // Double-sided, 4 pages: [1] [2 3] [4].
        let designs = [design(1, DesignKind::Page), design(2, DesignKind::Spread)];
        let plans = plan_pages(&album(4, true), &[(1, 1), (2, 2), (4, 1)], &designs);
        let summary: Vec<_> = plans.iter().map(|p| (p.page, p.first_page, p.x_offset_mm, p.design_id)).collect();
        assert_eq!(summary, [(1, 1, 0.0, Some(1)), (2, 2, 0.0, Some(2)), (3, 2, 210.0, Some(2)), (4, 4, 0.0, Some(1))]);
    }

    #[test]
    fn a_selection_of_the_wrong_kind_leaves_the_page_blank() {
        let designs = [design(1, DesignKind::Page)];
        let plans = plan_pages(&album(3, true), &[(2, 1)], &designs);
        assert_eq!(plans[1].design_id, None);
    }

    #[test]
    fn only_the_page_designs_areas_are_used_in_paint_order() {
        let areas = [area(1, 5, (50.0, 50.0), (20.0, 20.0), 3), area(2, 6, (50.0, 50.0), (20.0, 20.0), 1), area(3, 5, (90.0, 50.0), (20.0, 20.0), 1)];
        assert_eq!(design_areas(&areas, Some(5)).iter().map(|a| a.id).collect::<Vec<_>>(), [3, 1]);
        assert!(design_areas(&areas, None).is_empty());
    }

    #[test]
    fn a_pages_pictures_are_its_filled_areas() {
        let areas = vec![area(1, 5, (50.0, 50.0), (20.0, 20.0), 1), area(2, 5, (90.0, 50.0), (20.0, 20.0), 2)];
        let photos = vec![photo(2, 2), photo(4, 1)];
        let plan = PagePlan { page: 3, first_page: 2, x_offset_mm: 210.0, design_id: Some(5) };
        let placed = placed_photos(&plan, &areas, &photos);
        assert_eq!(placed.iter().map(|(a, _)| a.id).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn touching_areas_keep_square_corners_where_they_meet() {
        let areas = [area(1, 5, (50.0, 50.0), (20.0, 20.0), 1), area(2, 5, (70.0, 50.0), (20.0, 20.0), 1)];
        // Area 1's right corners touch area 2's left edge.
        assert_eq!(area_radii(&areas, &areas[0]), [5.0, 0.0, 0.0, 5.0]);
    }

    #[test]
    fn the_page_matrix_flips_design_mm_into_pdf_points() {
        let m = page_matrix((210.0, 297.0), 0.0, 1.0, (0.0, 0.0));
        assert!(close(apply(m, (0.0, 0.0)), (0.0, 297.0 * PT_PER_MM)));
        assert!(close(apply(m, (210.0, 297.0)), (210.0 * PT_PER_MM, 0.0)));
        // The right-hand page of a spread starts a page width into the design.
        let right = page_matrix((210.0, 297.0), 210.0, 1.0, (0.0, 0.0));
        assert!(close(apply(right, (210.0, 0.0)), (0.0, 297.0 * PT_PER_MM)));
        assert_eq!(page_size_pt((25.4, 25.4)), (72.0, 72.0));
    }

    #[test]
    fn a_scaled_page_matrix_fills_the_larger_paper() {
        // A 100 × 200 mm page on 200 × 400 mm paper: everything twice as big.
        let m = page_matrix((200.0, 400.0), 0.0, 2.0, (0.0, 0.0));
        assert!(close(apply(m, (0.0, 0.0)), (0.0, 400.0 * PT_PER_MM)));
        assert!(close(apply(m, (100.0, 200.0)), (200.0 * PT_PER_MM, 0.0)));
        assert!(close(apply(m, (10.0, 10.0)), (20.0 * PT_PER_MM, 380.0 * PT_PER_MM)));
        // The right-hand page of a spread is shifted by a scaled page width.
        let right = page_matrix((200.0, 400.0), 100.0, 2.0, (0.0, 0.0));
        assert!(close(apply(right, (100.0, 0.0)), (0.0, 400.0 * PT_PER_MM)));
        // A centring offset moves the page's top-left in from the paper's.
        let centred = page_matrix((202.0, 404.0), 0.0, 2.0, (1.0, 2.0));
        assert!(close(apply(centred, (0.0, 0.0)), (1.0 * PT_PER_MM, 402.0 * PT_PER_MM)));
    }

    fn keys(sizes: &[(album_layout::PaperChoice, (f64, f64))]) -> Vec<&str> {
        sizes.iter().map(|(p, _)| p.paper.key.as_str()).collect()
    }

    /// The standard sizes, as a freshly initialized settings database has them.
    fn builtins() -> Vec<album_layout::PaperChoice> {
        let papers: Vec<_> = crate::paper_defaults::DEFAULT_PAPER_SIZES.iter().map(|p| p.to_paper()).collect();
        album_layout::paper_choices(&papers, None)
    }

    #[test]
    fn an_albums_custom_paper_and_others_of_its_shape_are_offered() {
        let custom = |key: &str, w: f64, h: f64| crate::db::models::PaperSize { key: key.into(), name: key.into(), width_mm: w, height_mm: h };
        let papers = album_layout::paper_choices(&[custom("book", 200.0, 250.0), custom("big book", 400.0, 500.0), custom("square", 300.0, 300.0)], None);
        let matches = matching_paper_sizes((200.0, 250.0), &papers);
        assert_eq!(keys(&matches), ["book", "big book"]);
        assert_eq!(paper_choice_label(&matches[1].0, matches[1].1), "big book (400 × 500 mm)");
    }

    #[test]
    fn an_iso_album_can_be_exported_to_every_iso_size_but_not_to_letter() {
        let matches = matching_paper_sizes((210.0, 297.0), &builtins());
        let keys = keys(&matches);
        for series in ["A", "B", "C"] {
            for n in 0..=10 {
                assert!(keys.contains(&format!("{series}{n}").as_str()), "{series}{n}");
            }
        }
        assert_eq!(keys.len(), 33);
        assert!(!keys.contains(&"LETTER") && !keys.contains(&"LEGAL") && !keys.contains(&"EXECUTIVE"));
        assert!(matches.iter().all(|(_, (w, h))| w < h), "portrait");
    }

    #[test]
    fn a_landscape_album_is_offered_landscape_paper() {
        let matches = matching_paper_sizes((297.0, 210.0), &builtins());
        let a3 = matches.iter().find(|(p, _)| p.paper.key == "A3").unwrap();
        assert_eq!(a3.1, (420.0, 297.0));
        assert_eq!(paper_choice_label(&a3.0, a3.1), "A3 (420 × 297 mm)");
    }

    #[test]
    fn a_letter_album_has_only_its_own_paper() {
        assert_eq!(keys(&matching_paper_sizes((215.9, 279.4), &builtins())), ["LETTER"]);
        let letter = album_layout::PaperChoice::new(&crate::paper_defaults::default_for_key("LETTER").unwrap());
        assert_eq!(paper_choice_label(&letter, (215.9, 279.4)), "Letter (215.9 × 279.4 mm)");
    }

    #[test]
    fn custom_width_and_height_stay_locked_to_the_albums_aspect() {
        let album = (210.0, 297.0);
        assert!((locked_height(420.0, album) - 594.0).abs() < 1e-9);
        assert!((locked_width(594.0, album) - 420.0).abs() < 1e-9);
        assert!((locked_width(locked_height(333.3, album), album) - 333.3).abs() < 1e-9);
        assert!(same_aspect(album, (500.0, locked_height(500.0, album))));
        assert!(!same_aspect(album, (215.9, 279.4)));
    }

    #[test]
    fn custom_sizes_are_numbers_of_mm_in_range() {
        assert_eq!(parse_custom_size("297"), Ok(297.0));
        assert_eq!(parse_custom_size("297,5"), Ok(297.5));
        assert_eq!(parse_custom_size(" 420.0 "), Ok(420.0));
        for bad in ["", "0", "-5", "9.9", "5001", "wide", "NaN"] {
            assert!(parse_custom_size(bad).is_err(), "{bad:?}");
        }
        assert_eq!(format_mm(297.0), "297");
        assert_eq!(format_mm(707.1067), "707.1");
    }

    #[test]
    fn exporting_a4_as_a3_scales_up_without_stretching() {
        let (a4, a3) = ((210.0, 297.0), (297.0, 420.0));
        let scale = output_scale(a4, a3);
        // The tighter side (420 / 297) decides, so the page fits A3 both ways.
        assert!((scale - 420.0 / 297.0).abs() < 1e-9);
        assert!(a4.0 * scale <= a3.0 + 1e-9 && a4.1 * scale <= a3.1 + 1e-9);
        let offset = content_offset_mm(a4, a3, scale);
        assert!(offset.0 >= 0.0 && offset.1 >= 0.0 && offset.0 < 0.1 && offset.1 < 0.1);
        assert_eq!(scale_label(a4, a3), "Scale: 141%");
        // The album's own size: unscaled, not moved.
        assert_eq!(output_scale(a4, a4), 1.0);
        assert_eq!(content_offset_mm(a4, a4, 1.0), (0.0, 0.0));
    }

    /// Where image pixel `(px, py)` of an `image`-pixel image lands under `m` (PDF's image unit
    /// square has the top row at y = 1).
    fn pixel(m: Matrix, image: (u32, u32), px: f64, py: f64) -> Point {
        apply(m, (px / image.0 as f64, 1.0 - py / image.1 as f64))
    }

    #[test]
    fn the_image_matrix_maps_the_crop_onto_the_area() {
        let g = Geom { center: (100.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let image = (400, 300);
        let crop = (100.0, 50.0, 200.0, 100.0);
        let m = image_matrix(album_designs::placed_corners(&g), crop, image);
        assert!(close(pixel(m, image, 100.0, 50.0), (80.0, 40.0)), "crop top-left on area top-left");
        assert!(close(pixel(m, image, 300.0, 50.0), (120.0, 40.0)), "crop top-right on area top-right");
        assert!(close(pixel(m, image, 300.0, 150.0), (120.0, 60.0)), "crop bottom-right on area bottom-right");
    }

    #[test]
    fn the_image_matrix_turns_with_a_rotated_area() {
        let g = Geom { center: (100.0, 100.0), size: (40.0, 20.0), rotation_deg: 90.0 };
        let image = (200, 100);
        let corners = album_designs::placed_corners(&g);
        let m = image_matrix(corners, (0.0, 0.0, 200.0, 100.0), image);
        let all = g.corners();
        assert!(close(pixel(m, image, 0.0, 0.0), all[0]));
        assert!(close(pixel(m, image, 200.0, 0.0), all[1]));
        assert!(close(pixel(m, image, 200.0, 100.0), all[2]));
        assert!(close(pixel(m, image, 0.0, 100.0), all[3]));
    }

    #[test]
    fn the_text_matrix_puts_the_text_frame_on_the_turned_area() {
        let g = Geom { center: (50.0, 40.0), size: (30.0, 10.0), rotation_deg: 30.0 };
        let m = text_matrix(&g);
        let corners = g.corners();
        assert!(close(apply(m, (0.0, 0.0)), corners[0]));
        assert!(close(apply(m, (30.0, 0.0)), corners[1]));
        assert!(close(apply(m, (30.0, 10.0)), corners[2]));
        assert!(close(apply(m, (0.0, 10.0)), corners[3]));
    }

    #[test]
    fn target_pixels_caps_the_density_and_never_upscales() {
        // A 100 × 50 mm area at 150 DPI holds at most about 591 × 295 pixels.
        assert_eq!(target_pixels((4000, 2000), (100.0, 50.0), Some(150.0)), (591, 295));
        assert_eq!(target_pixels((4000, 2000), (100.0, 50.0), Some(300.0)), (1181, 591));
        assert_eq!(target_pixels((400, 200), (100.0, 50.0), Some(150.0)), (400, 200));
        assert_eq!(target_pixels((4000, 2000), (100.0, 50.0), None), (4000, 2000));
    }

    #[test]
    fn progress_labels_name_the_page_and_picture() {
        let p = ExportProgress { page: 3, pages: 24, picture: 2, pictures: 5 };
        assert_eq!(progress_labels(&p), ("Page 3 of 24".to_string(), "Picture 2 of 5".to_string()));
        let empty = ExportProgress { pictures: 0, ..p };
        assert_eq!(progress_labels(&empty).1, "No pictures on this page");
    }

    #[test]
    fn summary_messages_describe_how_the_export_ended() {
        let done = AlbumExportOutcome { pages_written: 4, total_pages: 4, ..Default::default() };
        assert_eq!(summary_message(&done), "Exported 4 of 4 pages.");
        let cancelled = AlbumExportOutcome { pages_written: 1, total_pages: 4, cancelled: true, ..Default::default() };
        assert!(summary_message(&cancelled).starts_with("Export cancelled after 1 of 4 pages."));
        let skipped = AlbumExportOutcome { errors: vec!["Page 2: a.cr2: unsupported".to_string()], ..done };
        assert!(summary_message(&skipped).contains("a.cr2: unsupported"));
    }

    #[test]
    fn the_snapshot_holds_the_albums_designs_photos_and_text() {
        use crate::scan::{ScanUnit, ScannedFile};
        let path = std::env::temp_dir().join(format!("photomatic-test-db-{}-album-export-snapshot.sqlite3", std::process::id()));
        std::fs::remove_file(&path).ok();
        let mut db = crate::db::ProjectDb::open(&path).unwrap();
        db.apply_scan_unit(&ScanUnit::RootFiles(vec![ScannedFile { relative_path: PathBuf::from("a.jpg"), extension: "jpg".to_string(), toplevel_dir: None }]))
            .unwrap();
        let image = db.list_images().unwrap().remove(0);
        let collection = db.create_collection("Trip", "", "t").unwrap();
        let album_id = db.create_album(collection, "Trip Album").unwrap();
        let album = db.get_album(album_id).unwrap().unwrap();
        let design = db.create_design(album_id, "page").unwrap();
        let area_id = db.create_area(&DesignAreaRecord { id: 0, design_id: design, ..area(0, design, (50.0, 50.0), (20.0, 20.0), 1) }).unwrap();
        db.select_design(album_id, 1, design).unwrap();
        db.place_photo(album_id, 1, area_id, &image.key).unwrap();
        let g = Geom { center: (40.0, 20.0), size: (80.0, 10.0), rotation_deg: 0.0 };
        db.create_text_area(&TextAreaRecord { text: "Hi".to_string(), ..album_text::new_text_area(album_id, 1, g, &[]) }).unwrap();

        let snapshot = load_snapshot(&db, &album, Path::new("C:\\photos")).unwrap();
        assert_eq!(snapshot.album, album);
        // The album's two default designs (Default Page, Default Spread) come first.
        assert_eq!(snapshot.designs.iter().map(|d| (d.id == design, d.is_default)).collect::<Vec<_>>(), [(false, true), (false, true), (true, false)]);
        assert_eq!(snapshot.selections, [(1, design)]);
        assert_eq!(snapshot.areas.iter().map(|a| a.id).collect::<Vec<_>>(), [area_id]);
        assert_eq!(snapshot.photos.iter().map(|p| p.image_key.clone()).collect::<Vec<_>>(), [image.key.clone()]);
        assert_eq!(snapshot.images.get(&image.key).map(|i| i.path.as_str()), Some("a.jpg"));
        assert_eq!(snapshot.text_areas.iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["Hi"]);
        assert_eq!(snapshot.source_dir, PathBuf::from("C:\\photos"));
        drop(db);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn gdi_paths_become_path_ops_in_mm() {
        use winapi::um::wingdi::{PT_BEZIERTO, PT_CLOSEFIGURE, PT_LINETO, PT_MOVETO};
        let points = [(0, 0), (100, 0), (100, 50), (50, 100), (0, 100)];
        let types = [PT_MOVETO as u8, PT_LINETO as u8, PT_BEZIERTO as u8, PT_BEZIERTO as u8, (PT_BEZIERTO | PT_CLOSEFIGURE) as u8];
        let ops = path_ops(&points, &types, 50.0);
        assert_eq!(
            ops,
            [PathOp::Move((0.0, 0.0)), PathOp::Line((2.0, 0.0)), PathOp::Curve((2.0, 1.0), (1.0, 2.0), (0.0, 2.0)), PathOp::Close]
        );
    }

    fn text_area(text: &str, underline: bool) -> TextAreaRecord {
        let g = Geom { center: (40.0, 20.0), size: (80.0, 40.0), rotation_deg: 0.0 };
        TextAreaRecord { text: text.to_string(), underline, font_face: "Arial".to_string(), font_size_pt: 24.0, ..album_text::new_text_area(1, 1, g, &[]) }
    }

    fn lowest_y(ops: &[PathOp]) -> f64 {
        ops.iter()
            .flat_map(|op| match *op {
                PathOp::Move(p) | PathOp::Line(p) => vec![p],
                PathOp::Curve(a, b, p) => vec![a, b, p],
                PathOp::Close => vec![],
            })
            .map(|p| p.1)
            .fold(f64::NEG_INFINITY, f64::max)
    }

    #[test]
    fn text_becomes_outlines_inside_its_area() {
        let ops = text_outline(&text_area("Hej æøå", false));
        assert!(matches!(ops.first(), Some(PathOp::Move(_))));
        assert!(ops.iter().any(|op| matches!(op, PathOp::Curve(..))));
        let y = lowest_y(&ops);
        assert!(y > 3.0 && y < 12.0, "one line of 24 pt text, lowest point {y} mm");
        assert!(text_outline(&text_area("", false)).is_empty());
    }

    fn highest_point(ops: &[PathOp]) -> (f64, f64) {
        ops.iter()
            .flat_map(|op| match *op {
                PathOp::Move(p) | PathOp::Line(p) => vec![p],
                PathOp::Curve(a, b, p) => vec![a, b, p],
                PathOp::Close => vec![],
            })
            .fold((f64::INFINITY, f64::INFINITY), |m, p| (m.0.min(p.0), m.1.min(p.1)))
    }

    #[test]
    fn the_margin_moves_the_text_outline_in() {
        let plain = highest_point(&text_outline(&text_area("ace", false)));
        let inset = highest_point(&text_outline(&TextAreaRecord { margin_mm: 5.0, ..text_area("ace", false) }));
        assert!((inset.0 - plain.0 - 5.0).abs() < 0.1, "left {plain:?} -> {inset:?}");
        assert!((inset.1 - plain.1 - 5.0).abs() < 0.1, "top {plain:?} -> {inset:?}");
    }

    #[test]
    fn a_see_through_background_fills_the_area_even_without_text() {
        let area = TextAreaRecord { background_color: 0xFF0000, background_alpha: 128, ..text_area("", false) };
        let mut c = ContentBuilder::new();
        draw_text(&mut c, &area, &[]);
        let ops = String::from_utf8(c.bytes().to_vec()).unwrap();
        assert!(ops.contains("/GA128 gs\n1 0 0 rg\n0 0 80 40 re\nf\n"), "{ops}");
        assert!(c.ext_gstate_resources().contains("/ca 0.502"));

        let opaque = TextAreaRecord { background_alpha: 255, ..area.clone() };
        let mut c = ContentBuilder::new();
        draw_text(&mut c, &opaque, &[]);
        assert!(!String::from_utf8(c.bytes().to_vec()).unwrap().contains("gs"), "a solid background needs no opacity");

        let mut c = ContentBuilder::new();
        draw_text(&mut c, &TextAreaRecord { background_alpha: 0, ..area }, &[]);
        assert!(c.bytes().is_empty(), "no background, no text: nothing drawn");
    }

    #[test]
    fn underlined_text_reaches_lower_than_plain_text() {
        let plain = lowest_y(&text_outline(&text_area("ace", false)));
        let underlined = lowest_y(&text_outline(&text_area("ace", true)));
        assert!(underlined > plain, "underline {underlined} below plain {plain}");
    }
}
