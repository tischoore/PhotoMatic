//! The pure rules behind the Album window: paper sizes, page orientation, the Pages and Safe
//! margin settings, how pages group into spreads (book-style when double-sided), what the
//! page-flip controls do, and the canvas/ruler geometry. Nothing here touches NWG or Win32, so
//! all of it is unit-tested directly; `album_view.rs` only paints and wires up what this decides.

use crate::db::models::AlbumRecord;

/// One paper size, in millimetres, portrait (width <= height).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperSize {
    /// What `album_settings.paper_size` stores.
    pub key: &'static str,
    /// What the Paper size combo box shows.
    pub label: &'static str,
    pub width_mm: f64,
    pub height_mm: f64,
}

const fn paper(key: &'static str, label: &'static str, width_mm: f64, height_mm: f64) -> PaperSize {
    PaperSize { key, label, width_mm, height_mm }
}

/// Every international paper size: the ISO 216 A and B series, the ISO 269 C series, and the
/// North American (ANSI) sizes, in the order the Paper size combo box lists them.
pub const PAPER_SIZES: [PaperSize; 38] = [
    paper("A0", "A0 (841 × 1189 mm)", 841.0, 1189.0),
    paper("A1", "A1 (594 × 841 mm)", 594.0, 841.0),
    paper("A2", "A2 (420 × 594 mm)", 420.0, 594.0),
    paper("A3", "A3 (297 × 420 mm)", 297.0, 420.0),
    paper("A4", "A4 (210 × 297 mm)", 210.0, 297.0),
    paper("A5", "A5 (148 × 210 mm)", 148.0, 210.0),
    paper("A6", "A6 (105 × 148 mm)", 105.0, 148.0),
    paper("A7", "A7 (74 × 105 mm)", 74.0, 105.0),
    paper("A8", "A8 (52 × 74 mm)", 52.0, 74.0),
    paper("A9", "A9 (37 × 52 mm)", 37.0, 52.0),
    paper("A10", "A10 (26 × 37 mm)", 26.0, 37.0),
    paper("B0", "B0 (1000 × 1414 mm)", 1000.0, 1414.0),
    paper("B1", "B1 (707 × 1000 mm)", 707.0, 1000.0),
    paper("B2", "B2 (500 × 707 mm)", 500.0, 707.0),
    paper("B3", "B3 (353 × 500 mm)", 353.0, 500.0),
    paper("B4", "B4 (250 × 353 mm)", 250.0, 353.0),
    paper("B5", "B5 (176 × 250 mm)", 176.0, 250.0),
    paper("B6", "B6 (125 × 176 mm)", 125.0, 176.0),
    paper("B7", "B7 (88 × 125 mm)", 88.0, 125.0),
    paper("B8", "B8 (62 × 88 mm)", 62.0, 88.0),
    paper("B9", "B9 (44 × 62 mm)", 44.0, 62.0),
    paper("B10", "B10 (31 × 44 mm)", 31.0, 44.0),
    paper("C0", "C0 (917 × 1297 mm)", 917.0, 1297.0),
    paper("C1", "C1 (648 × 917 mm)", 648.0, 917.0),
    paper("C2", "C2 (458 × 648 mm)", 458.0, 648.0),
    paper("C3", "C3 (324 × 458 mm)", 324.0, 458.0),
    paper("C4", "C4 (229 × 324 mm)", 229.0, 324.0),
    paper("C5", "C5 (162 × 229 mm)", 162.0, 229.0),
    paper("C6", "C6 (114 × 162 mm)", 114.0, 162.0),
    paper("C7", "C7 (81 × 114 mm)", 81.0, 114.0),
    paper("C8", "C8 (57 × 81 mm)", 57.0, 81.0),
    paper("C9", "C9 (40 × 57 mm)", 40.0, 57.0),
    paper("C10", "C10 (28 × 40 mm)", 28.0, 40.0),
    paper("LETTER", "Letter (8.5 × 11 in)", 215.9, 279.4),
    paper("LEGAL", "Legal (8.5 × 14 in)", 215.9, 355.6),
    paper("TABLOID", "Tabloid / Ledger (11 × 17 in)", 279.4, 431.8),
    paper("EXECUTIVE", "Executive (7.25 × 10.5 in)", 184.15, 266.7),
    paper("STATEMENT", "Statement (5.5 × 8.5 in)", 139.7, 215.9),
];

/// The paper size a new album starts with.
pub const DEFAULT_PAPER_KEY: &str = "A4";

/// The paper size stored as `key`, or A4 for an unknown key (so a hand-edited database never
/// leaves the album unpaintable).
pub fn paper_size(key: &str) -> &'static PaperSize {
    paper_index(key).map(|i| &PAPER_SIZES[i]).unwrap_or_else(|| paper_size(DEFAULT_PAPER_KEY))
}

/// The position of `key` in `PAPER_SIZES` (the combo box's selection index).
pub fn paper_index(key: &str) -> Option<usize> {
    PAPER_SIZES.iter().position(|p| p.key.eq_ignore_ascii_case(key))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}

impl Orientation {
    /// What `album_settings.orientation` stores.
    pub fn key(self) -> &'static str {
        match self {
            Orientation::Portrait => "portrait",
            Orientation::Landscape => "landscape",
        }
    }

    /// Anything other than `"landscape"` is portrait, the default.
    pub fn from_key(key: &str) -> Orientation {
        if key.eq_ignore_ascii_case("landscape") {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        }
    }
}

/// One page's (width, height) in millimetres: the paper's portrait size, swapped for landscape.
pub fn page_dimensions_mm(paper: &PaperSize, orientation: Orientation) -> (f64, f64) {
    match orientation {
        Orientation::Portrait => (paper.width_mm, paper.height_mm),
        Orientation::Landscape => (paper.height_mm, paper.width_mm),
    }
}

/// The text the Pages box shows for a page limit: `"*"` for none.
pub fn format_page_limit(limit: Option<i64>) -> String {
    match limit {
        None => "*".to_string(),
        Some(n) => n.to_string(),
    }
}

/// Parses the Pages box: `"*"` (or empty) is no limit, a whole number of at least 1 a fixed
/// count. `Err(())` for anything else, which the box reverts.
pub fn parse_page_limit(text: &str) -> Result<Option<i64>, ()> {
    let text = text.trim();
    if text.is_empty() || text == "*" {
        return Ok(None);
    }
    match text.parse::<i64>() {
        Ok(n) if n >= 1 => Ok(Some(n)),
        _ => Err(()),
    }
}

/// The album's page count after its Pages setting changes to `limit`: a fixed limit sets the
/// count to exactly that many pages, while switching to "*" keeps the pages it already has.
pub fn page_count_for_limit(current_count: i64, limit: Option<i64>) -> i64 {
    limit.unwrap_or(current_count).max(1)
}

/// The largest safe margin the page allows: just under half its shorter side, so the safe area
/// never collapses to nothing.
pub fn max_margin_mm(page_mm: (f64, f64)) -> f64 {
    (page_mm.0.min(page_mm.1) / 2.0 - 1.0).max(0.0)
}

/// Parses the Safe margin box (millimetres, `.` or `,` as the decimal separator): at least 0
/// and at most `max_margin_mm` for the page. `Err(())` otherwise, which the box reverts.
pub fn parse_margin(text: &str, page_mm: (f64, f64)) -> Result<f64, ()> {
    let value: f64 = text.trim().replace(',', ".").parse().map_err(|_| ())?;
    if value.is_finite() && value >= 0.0 && value <= max_margin_mm(page_mm) {
        Ok(value)
    } else {
        Err(())
    }
}

/// The largest default border width or corner radius for a `page_mm` page: half its shorter
/// side, the most a page-sized area could take (`album_designs::max_corner_radius`). A new
/// area's own size caps the default further (`area_default_for`).
pub fn max_area_default_mm(page_mm: (f64, f64)) -> f64 {
    crate::album_designs::max_corner_radius(page_mm)
}

/// Parses the Default border width / Default corner radius boxes: a number of mm, 0 or more
/// (`.` or `,` as the decimal separator), capped at `max_area_default_mm(page_mm)`.
pub fn parse_area_default(text: &str, page_mm: (f64, f64)) -> Result<f64, ()> {
    crate::album_designs::parse_corner_radius(text, page_mm)
}

/// The value a newly drawn `size` (mm) photo area starts with for album default `default_mm`:
/// the default, capped at half the area's shorter side (as the popup caps a typed value).
pub fn area_default_for(default_mm: f64, size: (f64, f64)) -> f64 {
    default_mm.clamp(0.0, crate::album_designs::max_corner_radius(size))
}

/// The text the Safe margin box shows: no trailing `.0` for whole millimetres.
pub fn format_margin(mm: f64) -> String {
    if mm.fract() == 0.0 {
        format!("{}", mm as i64)
    } else {
        format!("{mm}")
    }
}

// ---- Spreads ----

/// The pages shown side by side at one time. Double-sided albums follow book convention: page
/// 1 alone on the right (the front), then 2–3, 4–5, and so on; single-sided ones show one page
/// at a time, in `right`'s slot's place (`left` stays `None` and the canvas is one page wide).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spread {
    pub left: Option<i64>,
    pub right: Option<i64>,
}

/// How many spreads `page_count` pages make.
pub fn spread_count(page_count: i64, double_sided: bool) -> i64 {
    let pages = page_count.max(1);
    if double_sided {
        1 + pages / 2
    } else {
        pages
    }
}

/// The spread at `index` (0-based), clamped to the album's last spread.
pub fn spread_at(index: i64, page_count: i64, double_sided: bool) -> Spread {
    let pages = page_count.max(1);
    let index = index.clamp(0, spread_count(pages, double_sided) - 1);
    if !double_sided {
        return Spread { left: None, right: Some(index + 1) };
    }
    if index == 0 {
        return Spread { left: None, right: Some(1) };
    }
    let left = 2 * index;
    let right = left + 1;
    Spread { left: Some(left), right: (right <= pages).then_some(right) }
}

/// The spread holding `page` (1-based), clamped to the album's spreads.
pub fn spread_index_for_page(page: i64, page_count: i64, double_sided: bool) -> i64 {
    let page = page.max(1);
    let index = if double_sided { page / 2 } else { page - 1 };
    index.clamp(0, spread_count(page_count, double_sided) - 1)
}

/// The first page a spread shows: what `album_settings.current_page` stores.
pub fn first_page(spread: Spread) -> i64 {
    spread.left.or(spread.right).unwrap_or(1)
}

/// Whether the back page-flip control is enabled: everywhere but on the first spread.
pub fn can_flip_back(index: i64) -> bool {
    index > 0
}

/// What the forward page-flip control does on spread `index`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forward {
    /// Show the next spread.
    Next,
    /// The "+": add this many pages (and show them), growing the album.
    AddPages(i64),
    /// Greyed out: the last page of an album with a fixed page count.
    Disabled,
}

/// The forward control on spread `index`: the next spread while there is one; on the last
/// spread, "+" when the album has no page limit, greyed out when it has one.
pub fn forward_action(index: i64, page_count: i64, page_limit: Option<i64>, double_sided: bool) -> Forward {
    if index + 1 < spread_count(page_count, double_sided) {
        Forward::Next
    } else if page_limit.is_some() {
        Forward::Disabled
    } else {
        Forward::AddPages(pages_to_add(page_count, double_sided))
    }
}

/// How many pages "+" adds: a whole new spread (2 pages) when double-sided, completing the
/// last spread instead (1 page) when its right-hand page is still missing; 1 when single-sided.
pub fn pages_to_add(page_count: i64, double_sided: bool) -> i64 {
    if double_sided && page_count.max(1) % 2 == 1 {
        2
    } else {
        1
    }
}

/// The toolbar's position text, e.g. "Page 1 of 3" or "Pages 2–3 of 3".
pub fn spread_label(spread: Spread, page_count: i64) -> String {
    match (spread.left, spread.right) {
        (Some(l), Some(r)) => format!("Pages {l}–{r} of {page_count}"),
        (Some(p), None) | (None, Some(p)) => format!("Page {p} of {page_count}"),
        (None, None) => String::new(),
    }
}

// ---- Applying a setting change to an album ----
//
// Each returns the album as it should be saved: the changed setting plus whatever else it
// implies (the page count a limit fixes, a current page that still exists, a margin the new
// page still fits), so the Album window never has to know these rules.

/// The page size `album` currently uses, in millimetres.
pub fn album_page_mm(album: &AlbumRecord) -> (f64, f64) {
    page_dimensions_mm(paper_size(&album.paper_size), Orientation::from_key(&album.orientation))
}

/// The spread `album.current_page` is on.
pub fn album_spread_index(album: &AlbumRecord) -> i64 {
    spread_index_for_page(album.current_page, album.page_count, album.double_sided)
}

/// `album` with `current_page` moved to the first page of the spread holding it — after a
/// change that can make that page disappear or move to another spread.
fn normalized(mut album: AlbumRecord) -> AlbumRecord {
    album.page_count = album.page_count.max(1);
    let index = album_spread_index(&album);
    album.current_page = first_page(spread_at(index, album.page_count, album.double_sided));
    let max_margin = max_margin_mm(album_page_mm(&album));
    album.margin_mm = album.margin_mm.clamp(0.0, max_margin);
    let max_default = max_area_default_mm(album_page_mm(&album));
    album.default_border_width_mm = album.default_border_width_mm.clamp(0.0, max_default);
    album.default_corner_radius_mm = album.default_corner_radius_mm.clamp(0.0, max_default);
    album
}

pub fn with_paper(album: &AlbumRecord, paper_key: &str) -> AlbumRecord {
    normalized(AlbumRecord { paper_size: paper_size(paper_key).key.to_string(), ..album.clone() })
}

pub fn with_orientation(album: &AlbumRecord, orientation: Orientation) -> AlbumRecord {
    normalized(AlbumRecord { orientation: orientation.key().to_string(), ..album.clone() })
}

pub fn with_margin(album: &AlbumRecord, margin_mm: f64) -> AlbumRecord {
    normalized(AlbumRecord { margin_mm, ..album.clone() })
}

/// A new page limit; a fixed one also fixes the page count to it (`page_count_for_limit`).
pub fn with_page_limit(album: &AlbumRecord, limit: Option<i64>) -> AlbumRecord {
    normalized(AlbumRecord { page_limit: limit, page_count: page_count_for_limit(album.page_count, limit), ..album.clone() })
}

pub fn with_double_sided(album: &AlbumRecord, double_sided: bool) -> AlbumRecord {
    normalized(AlbumRecord { double_sided, ..album.clone() })
}

/// A new default border width for newly drawn photo areas (existing areas keep theirs).
pub fn with_default_border_width(album: &AlbumRecord, mm: f64) -> AlbumRecord {
    normalized(AlbumRecord { default_border_width_mm: mm, ..album.clone() })
}

/// A new default corner radius for newly drawn photo areas (existing areas keep theirs).
pub fn with_default_corner_radius(album: &AlbumRecord, mm: f64) -> AlbumRecord {
    normalized(AlbumRecord { default_corner_radius_mm: mm, ..album.clone() })
}

/// Locks or unlocks the album's settings (the padlock).
pub fn with_settings_locked(album: &AlbumRecord, settings_locked: bool) -> AlbumRecord {
    AlbumRecord { settings_locked, ..album.clone() }
}

/// Whether changing the album from `before` to `after` is allowed by the padlock: while
/// `before` is locked, Paper size, Orientation, Safe margin, Pages and Double-sided must stay
/// as they are. The name, flipping and adding pages, and the lock itself may always change.
pub fn locked_change_allowed(before: &AlbumRecord, after: &AlbumRecord) -> bool {
    !before.settings_locked
        || (before.paper_size == after.paper_size
            && before.orientation == after.orientation
            && before.margin_mm == after.margin_mm
            && before.page_limit == after.page_limit
            && before.double_sided == after.double_sided
            && before.default_border_width_mm == after.default_border_width_mm
            && before.default_corner_radius_mm == after.default_corner_radius_mm)
}

// ---- Removing pages ----

/// The pages (first, last) Remove Page takes out of `album` on the page/spread it shows: the
/// page when single-sided; when double-sided the whole spread (so every later spread keeps its
/// two pages together), or a lone last page alone. `None` where nothing can be removed: the
/// front page of a double-sided album (removing it would move every later page to the other
/// side, breaking up every spread), or the album's only page(s) — an album keeps at least one.
pub fn removable_pages(album: &AlbumRecord) -> Option<(i64, i64)> {
    let spread = spread_at(album_spread_index(album), album.page_count, album.double_sided);
    let (first, last) = match (spread.left, spread.right) {
        (Some(l), Some(r)) => (l, r),
        (Some(p), None) => (p, p),
        (None, Some(p)) if !album.double_sided => (p, p),
        _ => return None,
    };
    (album.page_count.max(1) - (last - first + 1) >= 1).then_some((first, last))
}

/// Where something stored against page/spread `first_page` ends up once pages `removed`
/// (first, last) are taken out: gone (`None`) inside them, moved up by their number after them,
/// unchanged before them. The rule `db::albums::remove_pages` carries out in SQL.
#[cfg(test)]
pub fn shifted_page(first_page: i64, removed: (i64, i64)) -> Option<i64> {
    let (first, last) = removed;
    if first_page < first {
        Some(first_page)
    } else if first_page <= last {
        None
    } else {
        Some(first_page - (last - first + 1))
    }
}

/// `album` without pages `removed` (first, last): fewer pages — and a fixed page count lowered
/// with them — showing the page/spread that now sits where the removed one was (or the new last
/// one). The settings lock is left as it is.
pub fn with_pages_removed(album: &AlbumRecord, removed: (i64, i64)) -> AlbumRecord {
    let count = removed.1 - removed.0 + 1;
    let page_count = (album.page_count - count).max(1);
    let page_limit = album.page_limit.map(|_| page_count);
    let shrunk = AlbumRecord { page_count, page_limit, ..album.clone() };
    let index = spread_index_for_page(removed.0.min(page_count), page_count, album.double_sided);
    with_spread(&shrunk, index)
}

/// Remove Page's confirmation question.
pub fn remove_pages_question(removed: (i64, i64)) -> String {
    let (what, its) = if removed.0 == removed.1 {
        (format!("page {}", removed.0), "Its")
    } else {
        (format!("pages {}\u{2013}{} (the whole spread)", removed.0, removed.1), "Their")
    };
    format!(
        "Remove {what} from the album?\n\n{its} photos and text are removed too, and the later pages move up. \
         This can't be undone."
    )
}

/// Shows spread `index` (clamped to the album's spreads).
pub fn with_spread(album: &AlbumRecord, index: i64) -> AlbumRecord {
    let spread = spread_at(index, album.page_count, album.double_sided);
    AlbumRecord { current_page: first_page(spread), ..album.clone() }
}

/// The forward page-flip control: the next spread, or the "+" — `pages` more pages, showing
/// the spread the first new page lands on. Unchanged when the control is greyed out.
pub fn with_forward(album: &AlbumRecord) -> AlbumRecord {
    let index = album_spread_index(album);
    match forward_action(index, album.page_count, album.page_limit, album.double_sided) {
        Forward::Next => with_spread(album, index + 1),
        Forward::AddPages(pages) => {
            let page_count = album.page_count + pages;
            let first_new = album.page_count + 1;
            let index = spread_index_for_page(first_new, page_count, album.double_sided);
            with_spread(&AlbumRecord { page_count, ..album.clone() }, index)
        }
        Forward::Disabled => album.clone(),
    }
}

/// The back page-flip control: the previous spread, if there is one.
pub fn with_back(album: &AlbumRecord) -> AlbumRecord {
    let index = album_spread_index(album);
    if can_flip_back(index) {
        with_spread(album, index - 1)
    } else {
        album.clone()
    }
}

// ---- Canvas geometry ----

/// A rectangle in canvas pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PxRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

/// Where everything goes on the canvas: the ruler bands along the left and bottom edges, and
/// the spread centred in the rest.
#[derive(Debug, Clone, PartialEq)]
pub struct CanvasLayout {
    /// Pixels per millimetre.
    pub scale: f64,
    /// The whole spread (one or two page slots), which the rulers measure from.
    pub spread: PxRect,
    /// The pages actually present, each with its page number.
    pub pages: Vec<(i64, PxRect)>,
    pub left_ruler: PxRect,
    pub bottom_ruler: PxRect,
}

/// The width of the ruler bands, in pixels.
pub const RULER_PX: i32 = 24;
/// Free space kept around the spread, in pixels.
pub const CANVAS_PADDING_PX: f64 = 20.0;

/// Lays out `spread` of `page_mm`-sized pages in a `client` (width, height) pixel canvas. A
/// double-sided spread is always two page slots wide, so page 1 sits on the right like a book
/// cover; a single-sided one is one slot wide.
pub fn canvas_layout(client: (i32, i32), page_mm: (f64, f64), spread: Spread, double_sided: bool) -> CanvasLayout {
    let (cw, ch) = (client.0.max(0), client.1.max(0));
    let area = PxRect { left: RULER_PX.min(cw), top: 0, right: cw, bottom: (ch - RULER_PX).max(0) };
    let slots = if double_sided { 2.0 } else { 1.0 };
    let content_mm = (page_mm.0 * slots, page_mm.1);
    let avail_w = (area.right - area.left) as f64 - 2.0 * CANVAS_PADDING_PX;
    let avail_h = (area.bottom - area.top) as f64 - 2.0 * CANVAS_PADDING_PX;
    let scale = (avail_w / content_mm.0).min(avail_h / content_mm.1).max(0.01);

    let spread_w = (content_mm.0 * scale).round() as i32;
    let spread_h = (content_mm.1 * scale).round() as i32;
    let left = area.left + ((area.right - area.left) - spread_w) / 2;
    let top = area.top + ((area.bottom - area.top) - spread_h) / 2;
    let spread_rect = PxRect { left, top, right: left + spread_w, bottom: top + spread_h };

    let page_w = (page_mm.0 * scale).round() as i32;
    let slot = |i: i32| PxRect { left: left + i * page_w, top, right: left + (i + 1) * page_w, bottom: top + spread_h };
    let mut pages = Vec::new();
    if double_sided {
        if let Some(p) = spread.left {
            pages.push((p, slot(0)));
        }
        if let Some(p) = spread.right {
            pages.push((p, slot(1)));
        }
    } else if let Some(p) = spread.right.or(spread.left) {
        pages.push((p, slot(0)));
    }

    CanvasLayout {
        scale,
        spread: spread_rect,
        pages,
        left_ruler: PxRect { left: 0, top: 0, right: area.left, bottom: area.bottom },
        bottom_ruler: PxRect { left: area.left, top: area.bottom, right: cw, bottom: ch },
    }
}

/// Which side of its page a page number is printed on, out in the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberSide {
    /// Left of the page, the text ending `PAGE_NUMBER_GAP_PX` before its left edge.
    Left,
    /// Right of the page, the text starting `PAGE_NUMBER_GAP_PX` after its right edge.
    Right,
}

/// A page number beside its page: the text, the side, and the point it is anchored to (on the
/// page's outer edge, offset by the gap, level with the page's bottom edge, like a book's folio).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageNumberLabel {
    pub text: String,
    pub side: NumberSide,
    pub x: i32,
    pub bottom: i32,
}

/// The space between a page and its number, in pixels.
pub const PAGE_NUMBER_GAP_PX: i32 = 4;

/// The page numbers to print beside the pages shown: a double-sided spread's left page gets its
/// number on the left, its right page on the right; a single page (single-sided) on the right.
pub fn page_number_labels(layout: &CanvasLayout, double_sided: bool) -> Vec<PageNumberLabel> {
    layout
        .pages
        .iter()
        .map(|(number, page)| {
            let left = double_sided && page.left == layout.spread.left && page.right < layout.spread.right;
            let (side, x) = if left {
                (NumberSide::Left, page.left - PAGE_NUMBER_GAP_PX)
            } else {
                (NumberSide::Right, page.right + PAGE_NUMBER_GAP_PX)
            };
            PageNumberLabel { text: number.to_string(), side, x, bottom: page.bottom }
        })
        .collect()
}

/// The safe area inside `page`: `margin_mm` in from every edge.
pub fn margin_rect(page: PxRect, margin_mm: f64, scale: f64) -> PxRect {
    let inset = (margin_mm * scale).round() as i32;
    PxRect { left: page.left + inset, top: page.top + inset, right: page.right - inset, bottom: page.bottom - inset }
}

/// How long a ruler tick is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TickKind {
    Millimetre,
    HalfCentimetre,
    Centimetre,
}

/// One ruler tick, `offset_px` from where the ruler's 0 is, with the centimetre number to
/// print beside it if there is room.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tick {
    pub mm: i64,
    pub offset_px: i32,
    pub kind: TickKind,
    pub label: Option<String>,
}

/// The smallest gap between ruler ticks, and between their labels, in pixels.
const MIN_TICK_GAP_PX: f64 = 3.0;
const MIN_LABEL_GAP_PX: f64 = 28.0;

/// The ticks of a metric ruler `length_mm` long at `scale` pixels per millimetre. Millimetre
/// ticks are dropped when they would crowd closer than a few pixels (then half-centimetres, at
/// very small scales), and labels are thinned to every 1, 2, 5, 10, ... centimetres so they
/// never overlap.
pub fn ruler_ticks(length_mm: f64, scale: f64) -> Vec<Tick> {
    if scale <= 0.0 || length_mm <= 0.0 {
        return Vec::new();
    }
    let step_mm = if scale >= MIN_TICK_GAP_PX {
        1
    } else if 5.0 * scale >= MIN_TICK_GAP_PX {
        5
    } else {
        10
    };
    let label_every_cm = [1, 2, 5, 10, 20, 50, 100]
        .into_iter()
        .find(|cm| (*cm as f64) * 10.0 * scale >= MIN_LABEL_GAP_PX)
        .unwrap_or(100);
    let end = length_mm.floor() as i64;
    (0..=end)
        .step_by(step_mm as usize)
        .map(|mm| {
            let kind = if mm % 10 == 0 {
                TickKind::Centimetre
            } else if mm % 5 == 0 {
                TickKind::HalfCentimetre
            } else {
                TickKind::Millimetre
            };
            let label = (kind == TickKind::Centimetre && (mm / 10) % label_every_cm == 0).then(|| (mm / 10).to_string());
            Tick { mm, offset_px: (mm as f64 * scale).round() as i32, kind, label }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_and_ansi_paper_sizes_have_their_standard_dimensions() {
        let size = |key: &str| (paper_size(key).width_mm, paper_size(key).height_mm);
        assert_eq!(size("A4"), (210.0, 297.0));
        assert_eq!(size("A0"), (841.0, 1189.0));
        assert_eq!(size("A10"), (26.0, 37.0));
        assert_eq!(size("B5"), (176.0, 250.0));
        assert_eq!(size("C4"), (229.0, 324.0));
        assert_eq!(size("LETTER"), (215.9, 279.4));
        assert_eq!(size("LEGAL"), (215.9, 355.6));
        assert_eq!(size("TABLOID"), (279.4, 431.8));
    }

    #[test]
    fn every_paper_size_is_portrait_and_has_a_unique_key() {
        for (i, paper) in PAPER_SIZES.iter().enumerate() {
            assert!(paper.width_mm <= paper.height_mm, "{}", paper.key);
            assert_eq!(paper_index(paper.key), Some(i), "{}", paper.key);
        }
    }

    #[test]
    fn the_iso_series_are_complete_from_0_to_10() {
        for series in ["A", "B", "C"] {
            for n in 0..=10 {
                assert!(paper_index(&format!("{series}{n}")).is_some(), "{series}{n}");
            }
        }
    }

    #[test]
    fn an_unknown_paper_key_falls_back_to_a4() {
        assert_eq!(paper_size("nonsense").key, "A4");
        assert_eq!(paper_size("a5").key, "A5");
    }

    #[test]
    fn landscape_swaps_width_and_height() {
        let a4 = paper_size("A4");
        assert_eq!(page_dimensions_mm(a4, Orientation::Portrait), (210.0, 297.0));
        assert_eq!(page_dimensions_mm(a4, Orientation::Landscape), (297.0, 210.0));
    }

    #[test]
    fn orientation_round_trips_through_its_key_and_defaults_to_portrait() {
        for o in [Orientation::Portrait, Orientation::Landscape] {
            assert_eq!(Orientation::from_key(o.key()), o);
        }
        assert_eq!(Orientation::from_key(""), Orientation::Portrait);
    }

    #[test]
    fn page_limit_parses_a_star_or_a_positive_whole_number() {
        assert_eq!(parse_page_limit("*"), Ok(None));
        assert_eq!(parse_page_limit(" "), Ok(None));
        assert_eq!(parse_page_limit("12"), Ok(Some(12)));
        assert_eq!(parse_page_limit("0"), Err(()));
        assert_eq!(parse_page_limit("-3"), Err(()));
        assert_eq!(parse_page_limit("abc"), Err(()));
        assert_eq!(parse_page_limit("2.5"), Err(()));
    }

    #[test]
    fn page_limit_formats_none_as_a_star() {
        assert_eq!(format_page_limit(None), "*");
        assert_eq!(format_page_limit(Some(4)), "4");
    }

    #[test]
    fn a_fixed_limit_sets_the_page_count_and_star_keeps_it() {
        assert_eq!(page_count_for_limit(3, Some(8)), 8);
        assert_eq!(page_count_for_limit(9, Some(2)), 2);
        assert_eq!(page_count_for_limit(5, None), 5);
    }

    #[test]
    fn margin_parses_millimetres_within_the_page() {
        let a4 = (210.0, 297.0);
        assert_eq!(parse_margin("10", a4), Ok(10.0));
        assert_eq!(parse_margin("12,5", a4), Ok(12.5));
        assert_eq!(parse_margin("0", a4), Ok(0.0));
        assert_eq!(parse_margin("-1", a4), Err(()));
        assert_eq!(parse_margin("105", a4), Err(()));
        assert_eq!(parse_margin("wide", a4), Err(()));
    }

    #[test]
    fn margin_formats_without_a_trailing_zero() {
        assert_eq!(format_margin(10.0), "10");
        assert_eq!(format_margin(12.5), "12.5");
    }

    #[test]
    fn double_sided_spreads_follow_book_convention() {
        assert_eq!(spread_at(0, 5, true), Spread { left: None, right: Some(1) });
        assert_eq!(spread_at(1, 5, true), Spread { left: Some(2), right: Some(3) });
        assert_eq!(spread_at(2, 5, true), Spread { left: Some(4), right: Some(5) });
        assert_eq!(spread_count(5, true), 3);
    }

    #[test]
    fn an_even_double_sided_album_ends_on_a_lone_left_page() {
        assert_eq!(spread_count(4, true), 3);
        assert_eq!(spread_at(2, 4, true), Spread { left: Some(4), right: None });
    }

    #[test]
    fn single_sided_spreads_are_one_page_each() {
        assert_eq!(spread_count(3, false), 3);
        assert_eq!(spread_at(2, 3, false), Spread { left: None, right: Some(3) });
    }

    #[test]
    fn spread_at_clamps_past_the_last_spread() {
        assert_eq!(spread_at(9, 3, true), Spread { left: Some(2), right: Some(3) });
    }

    #[test]
    fn spread_index_for_page_finds_the_spread_showing_it() {
        assert_eq!(spread_index_for_page(1, 5, true), 0);
        assert_eq!(spread_index_for_page(2, 5, true), 1);
        assert_eq!(spread_index_for_page(3, 5, true), 1);
        assert_eq!(spread_index_for_page(5, 5, true), 2);
        assert_eq!(spread_index_for_page(3, 5, false), 2);
        assert_eq!(spread_index_for_page(40, 5, false), 4);
    }

    #[test]
    fn first_page_is_the_left_page_or_the_lone_right_one() {
        assert_eq!(first_page(Spread { left: None, right: Some(1) }), 1);
        assert_eq!(first_page(Spread { left: Some(4), right: Some(5) }), 4);
    }

    #[test]
    fn back_flip_is_disabled_only_on_the_first_spread() {
        assert!(!can_flip_back(0));
        assert!(can_flip_back(1));
    }

    #[test]
    fn forward_is_next_until_the_last_spread() {
        assert_eq!(forward_action(0, 5, None, true), Forward::Next);
        assert_eq!(forward_action(1, 5, Some(5), true), Forward::Next);
    }

    #[test]
    fn forward_on_the_last_page_of_a_fixed_album_is_disabled() {
        assert_eq!(forward_action(2, 4, Some(4), true), Forward::Disabled);
        assert_eq!(forward_action(3, 4, Some(4), false), Forward::Disabled);
    }

    #[test]
    fn forward_on_the_last_spread_of_an_unlimited_album_adds_pages() {
        assert_eq!(forward_action(0, 1, None, true), Forward::AddPages(2));
        assert_eq!(forward_action(0, 1, None, false), Forward::AddPages(1));
    }

    #[test]
    fn add_pages_completes_a_lone_left_page_first() {
        assert_eq!(pages_to_add(3, true), 2);
        assert_eq!(pages_to_add(4, true), 1);
        assert_eq!(pages_to_add(4, false), 1);
    }

    #[test]
    fn spread_label_names_one_or_two_pages() {
        assert_eq!(spread_label(Spread { left: None, right: Some(1) }, 3), "Page 1 of 3");
        assert_eq!(spread_label(Spread { left: Some(2), right: Some(3) }, 3), "Pages 2–3 of 3");
    }

    #[test]
    fn canvas_layout_puts_page_one_in_the_right_slot_of_a_double_sided_spread() {
        let layout = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: None, right: Some(1) }, true);
        assert_eq!(layout.pages.len(), 1);
        let (page, rect) = layout.pages[0];
        assert_eq!(page, 1);
        assert_eq!(rect.right, layout.spread.right);
        assert!(rect.left > layout.spread.left);
    }

    #[test]
    fn canvas_layout_fits_the_spread_inside_the_padded_area() {
        let layout = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: Some(2), right: Some(3) }, true);
        let pad = CANVAS_PADDING_PX as i32;
        assert!(layout.spread.left >= RULER_PX + pad - 1);
        assert!(layout.spread.right <= 1000 - pad + 1);
        assert!(layout.spread.top >= pad - 1);
        assert!(layout.spread.bottom <= 600 - RULER_PX - pad + 1);
        // Height-bound here: 556 px available over 297 mm.
        assert!((layout.scale - (600.0 - 24.0 - 40.0) / 297.0).abs() < 1e-9);
        assert_eq!(layout.pages[0].1.right, layout.pages[1].1.left);
    }

    #[test]
    fn canvas_layout_reserves_the_ruler_bands() {
        let layout = canvas_layout((800, 500), (210.0, 297.0), Spread { left: None, right: Some(1) }, false);
        assert_eq!(layout.left_ruler, PxRect { left: 0, top: 0, right: RULER_PX, bottom: 500 - RULER_PX });
        assert_eq!(layout.bottom_ruler, PxRect { left: RULER_PX, top: 500 - RULER_PX, right: 800, bottom: 500 });
    }

    #[test]
    fn canvas_layout_survives_a_zero_sized_canvas() {
        let layout = canvas_layout((0, 0), (210.0, 297.0), Spread { left: None, right: Some(1) }, true);
        assert!(layout.scale > 0.0);
    }

    #[test]
    fn page_numbers_sit_outside_the_left_and_right_pages() {
        let layout = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: Some(2), right: Some(3) }, true);
        let labels = page_number_labels(&layout, true);
        let (left, right) = (layout.pages[0].1, layout.pages[1].1);
        assert_eq!(labels.len(), 2);
        assert_eq!(labels[0], PageNumberLabel { text: "2".into(), side: NumberSide::Left, x: left.left - PAGE_NUMBER_GAP_PX, bottom: left.bottom });
        assert_eq!(labels[1], PageNumberLabel { text: "3".into(), side: NumberSide::Right, x: right.right + PAGE_NUMBER_GAP_PX, bottom: right.bottom });
    }

    #[test]
    fn a_lone_page_numbers_on_its_outer_side() {
        let front = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: None, right: Some(1) }, true);
        assert_eq!(page_number_labels(&front, true)[0].side, NumberSide::Right);
        let last = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: Some(4), right: None }, true);
        assert_eq!(page_number_labels(&last, true)[0].side, NumberSide::Left);
        let single = canvas_layout((1000, 600), (210.0, 297.0), Spread { left: None, right: Some(2) }, false);
        let label = &page_number_labels(&single, false)[0];
        assert_eq!((label.text.as_str(), label.side), ("2", NumberSide::Right));
    }

    #[test]
    fn margin_rect_insets_every_edge() {
        let page = PxRect { left: 100, top: 50, right: 310, bottom: 347 };
        assert_eq!(margin_rect(page, 10.0, 1.0), PxRect { left: 110, top: 60, right: 300, bottom: 337 });
        assert_eq!(margin_rect(page, 10.0, 2.0), PxRect { left: 120, top: 70, right: 290, bottom: 327 });
    }

    #[test]
    fn ruler_ticks_every_millimetre_at_a_large_scale() {
        let ticks = ruler_ticks(20.0, 4.0);
        assert_eq!(ticks.len(), 21);
        assert_eq!(ticks[5].kind, TickKind::HalfCentimetre);
        assert_eq!(ticks[10].kind, TickKind::Centimetre);
        assert_eq!(ticks[10].offset_px, 40);
        assert_eq!(ticks[3].kind, TickKind::Millimetre);
        assert_eq!(ticks[10].label.as_deref(), Some("1"));
        assert_eq!(ticks[3].label, None);
    }

    #[test]
    fn ruler_ticks_drop_millimetres_and_thin_labels_at_a_small_scale() {
        let ticks = ruler_ticks(300.0, 1.0);
        assert!(ticks.iter().all(|t| t.mm % 5 == 0));
        let labels: Vec<&str> = ticks.iter().filter_map(|t| t.label.as_deref()).collect();
        // 10 px per cm: a label every 5 cm keeps them >= 28 px apart.
        assert_eq!(labels, vec!["0", "5", "10", "15", "20", "25", "30"]);
    }

    fn album() -> AlbumRecord {
        AlbumRecord {
            id: 1,
            guid: "g".to_string(),
            collection_id: 1,
            name: "Trip".to_string(),
            paper_size: "A4".to_string(),
            orientation: "portrait".to_string(),
            margin_mm: 10.0,
            page_count: 1,
            page_limit: None,
            double_sided: true,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
        }
    }

    fn showing(page_count: i64, double_sided: bool, current_page: i64) -> AlbumRecord {
        AlbumRecord { page_count, double_sided, current_page, ..album() }
    }

    #[test]
    fn remove_page_takes_the_shown_page_or_the_whole_spread() {
        // Single-sided: the page shown.
        assert_eq!(removable_pages(&showing(5, false, 3)), Some((3, 3)));
        assert_eq!(removable_pages(&showing(5, false, 1)), Some((1, 1)));
        // Double-sided: both pages of a spread, a lone last page alone.
        assert_eq!(removable_pages(&showing(5, true, 2)), Some((2, 3)));
        assert_eq!(removable_pages(&showing(4, true, 4)), Some((4, 4)));
    }

    #[test]
    fn the_front_page_and_the_last_remaining_pages_cannot_be_removed() {
        assert_eq!(removable_pages(&showing(5, true, 1)), None, "double-sided front page");
        assert_eq!(removable_pages(&showing(1, false, 1)), None, "the only page");
        assert_eq!(removable_pages(&showing(1, true, 1)), None);
    }

    #[test]
    fn stored_pages_are_dropped_or_moved_up_past_the_removed_ones() {
        assert_eq!(shifted_page(1, (2, 3)), Some(1));
        assert_eq!(shifted_page(2, (2, 3)), None);
        assert_eq!(shifted_page(3, (2, 3)), None);
        assert_eq!(shifted_page(4, (2, 3)), Some(2));
        assert_eq!(shifted_page(7, (4, 4)), Some(6));
    }

    #[test]
    fn removing_pages_shrinks_the_album_and_shows_what_moved_into_place() {
        // A middle spread: the next spread moves into its place and is shown.
        let after = with_pages_removed(&showing(7, true, 4), (4, 5));
        assert_eq!((after.page_count, after.current_page, after.page_limit), (5, 4, None));
        // The last spread: the new last spread is shown.
        let after = with_pages_removed(&showing(5, true, 4), (4, 5));
        assert_eq!((after.page_count, after.current_page), (3, 2));
        // Single-sided last page.
        let after = with_pages_removed(&showing(3, false, 3), (3, 3));
        assert_eq!((after.page_count, after.current_page), (2, 2));
    }

    #[test]
    fn removing_pages_lowers_a_fixed_page_count_even_while_locked() {
        let fixed = AlbumRecord { page_limit: Some(6), settings_locked: true, ..showing(6, false, 2) };
        let after = with_pages_removed(&fixed, (2, 2));
        assert_eq!((after.page_count, after.page_limit), (5, Some(5)));
        assert!(after.settings_locked);
    }

    #[test]
    fn the_remove_question_names_the_pages() {
        assert!(remove_pages_question((4, 4)).starts_with("Remove page 4 from the album?\n\nIts photos"));
        assert!(remove_pages_question((2, 3)).starts_with("Remove pages 2\u{2013}3 (the whole spread) from the album?\n\nTheir photos"));
    }

    #[test]
    fn a_locked_album_refuses_every_settings_change() {
        let locked = with_settings_locked(&album(), true);
        assert!(locked.settings_locked);
        for changed in [
            with_paper(&locked, "LETTER"),
            with_orientation(&locked, Orientation::Landscape),
            with_margin(&locked, 15.0),
            with_page_limit(&locked, Some(4)),
            with_double_sided(&locked, false),
            with_default_border_width(&locked, 2.0),
            with_default_corner_radius(&locked, 5.0),
        ] {
            assert!(!locked_change_allowed(&locked, &changed), "{changed:?}");
        }
    }

    #[test]
    fn a_locked_album_can_still_be_renamed_flipped_grown_and_unlocked() {
        let locked = with_settings_locked(&album(), true);
        let renamed = AlbumRecord { name: "Other".to_string(), ..locked.clone() };
        assert!(locked_change_allowed(&locked, &renamed));
        let grown = with_forward(&locked);
        assert!(grown.page_count > locked.page_count);
        assert!(locked_change_allowed(&locked, &grown));
        assert!(locked_change_allowed(&locked, &with_back(&grown)));
        let unlocked = with_settings_locked(&locked, false);
        assert!(!unlocked.settings_locked);
        assert!(locked_change_allowed(&locked, &unlocked));
    }

    #[test]
    fn an_unlocked_album_allows_every_settings_change() {
        let open = album();
        assert!(locked_change_allowed(&open, &with_paper(&open, "LETTER")));
        assert!(locked_change_allowed(&open, &with_double_sided(&open, false)));
        assert!(locked_change_allowed(&open, &with_settings_locked(&open, true)));
        assert!(locked_change_allowed(&open, &with_default_border_width(&open, 2.0)));
        assert!(locked_change_allowed(&open, &with_default_corner_radius(&open, 5.0)));
    }

    #[test]
    fn the_photo_area_defaults_are_millimetres_up_to_half_the_page() {
        let a4 = (210.0, 297.0);
        assert_eq!(parse_area_default("2,5", a4), Ok(2.5));
        assert_eq!(parse_area_default(" 0 ", a4), Ok(0.0));
        assert_eq!(parse_area_default("500", a4), Ok(105.0));
        assert!(parse_area_default("-1", a4).is_err());
        assert!(parse_area_default("wide", a4).is_err());
        let set = with_default_corner_radius(&with_default_border_width(&album(), 1.5), 4.0);
        assert_eq!((set.default_border_width_mm, set.default_corner_radius_mm), (1.5, 4.0));
        // A smaller paper caps them at half its shorter side, as it caps the safe margin.
        let big = with_default_corner_radius(&album(), 100.0);
        assert_eq!(with_paper(&big, "A10").default_corner_radius_mm, 13.0);
    }

    #[test]
    fn a_new_photo_area_takes_the_defaults_capped_to_its_size() {
        assert_eq!(area_default_for(4.0, (60.0, 40.0)), 4.0);
        assert_eq!(area_default_for(30.0, (60.0, 40.0)), 20.0);
        assert_eq!(area_default_for(0.0, (60.0, 40.0)), 0.0);
    }

    #[test]
    fn plus_on_a_new_double_sided_album_adds_and_shows_pages_two_and_three() {
        let grown = with_forward(&album());
        assert_eq!((grown.page_count, grown.current_page), (3, 2));
        assert_eq!(grown.page_limit, None);
    }

    #[test]
    fn plus_on_a_single_sided_album_adds_one_page() {
        let single = AlbumRecord { double_sided: false, ..album() };
        let grown = with_forward(&single);
        assert_eq!((grown.page_count, grown.current_page), (2, 2));
    }

    #[test]
    fn forward_moves_to_the_next_spread_without_adding_pages() {
        let five = AlbumRecord { page_count: 5, ..album() };
        let moved = with_forward(&five);
        assert_eq!((moved.page_count, moved.current_page), (5, 2));
    }

    #[test]
    fn forward_on_the_last_page_of_a_fixed_album_changes_nothing() {
        let fixed = AlbumRecord { page_count: 4, page_limit: Some(4), current_page: 4, ..album() };
        assert_eq!(with_forward(&fixed), fixed);
    }

    #[test]
    fn back_moves_to_the_previous_spread_and_stops_at_the_first() {
        let five = AlbumRecord { page_count: 5, current_page: 4, ..album() };
        assert_eq!(with_back(&five).current_page, 2);
        assert_eq!(with_back(&album()), album());
    }

    #[test]
    fn a_smaller_page_limit_pulls_the_current_page_back_inside_the_album() {
        let long = AlbumRecord { page_count: 9, current_page: 8, ..album() };
        let short = with_page_limit(&long, Some(4));
        assert_eq!((short.page_count, short.page_limit, short.current_page), (4, Some(4), 4));
    }

    #[test]
    fn switching_to_single_sided_keeps_the_first_page_of_the_spread() {
        let five = AlbumRecord { page_count: 5, current_page: 2, ..album() };
        let single = with_double_sided(&five, false);
        assert_eq!(single.current_page, 2);
        let back = with_double_sided(&AlbumRecord { current_page: 3, ..single }, true);
        assert_eq!(back.current_page, 2);
    }

    #[test]
    fn a_smaller_paper_clamps_a_margin_that_no_longer_fits() {
        let wide = AlbumRecord { margin_mm: 50.0, ..album() };
        let tiny = with_paper(&wide, "A10");
        assert_eq!(tiny.paper_size, "A10");
        assert_eq!(tiny.margin_mm, max_margin_mm((26.0, 37.0)));
    }

    #[test]
    fn orientation_and_margin_changes_are_applied() {
        assert_eq!(with_orientation(&album(), Orientation::Landscape).orientation, "landscape");
        assert_eq!(with_margin(&album(), 5.0).margin_mm, 5.0);
        assert_eq!(album_page_mm(&with_orientation(&album(), Orientation::Landscape)), (297.0, 210.0));
    }

    #[test]
    fn ruler_ticks_is_empty_for_a_degenerate_ruler() {
        assert!(ruler_ticks(0.0, 2.0).is_empty());
        assert!(ruler_ticks(100.0, 0.0).is_empty());
    }
}
