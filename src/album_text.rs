//! The rules behind Album mode's text areas, kept free of NWG and SQLite so they are unit-tested
//! on their own: alignment, font sizes and their size on the canvas, which text areas a
//! page/spread shows (and in which order), new text areas' defaults, rescaling on a paper
//! change, the in-place edit box's rectangle, and the text areas' context-menu commands.
//!
//! A text area belongs to one page/spread of an album, not to a design; its geometry is in that
//! page/spread's design coordinates (mm from the top-left of its left page), exactly like a
//! photo area's, so it reuses `album_designs`' geometry, snapping and mouse state machine.

use crate::album_designs::{self, DesignKind, Geom, Point, Shape};
use crate::album_layout::{self, PxRect};
use crate::db::models::{AlbumRecord, TextAreaRecord};

/// How a text area's lines are aligned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

impl TextAlign {
    pub const ALL: [TextAlign; 3] = [TextAlign::Left, TextAlign::Center, TextAlign::Right];

    /// The `album_text_areas.align` text.
    pub fn key(self) -> &'static str {
        match self {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
    }

    /// Parses `album_text_areas.align`; anything unknown is left-aligned.
    pub fn from_key(key: &str) -> TextAlign {
        match key {
            "center" => TextAlign::Center,
            "right" => TextAlign::Right,
            _ => TextAlign::Left,
        }
    }
}

/// The font a new text area starts with: the Windows UI font.
pub const DEFAULT_FONT_FACE: &str = "Segoe UI";
pub const DEFAULT_FONT_SIZE_PT: f64 = 12.0;

/// The Size submenu's sizes in points — the standard list Windows' font dialogs offer.
pub const FONT_SIZES: [f64; 16] = [8.0, 9.0, 10.0, 11.0, 12.0, 14.0, 16.0, 18.0, 20.0, 22.0, 24.0, 26.0, 28.0, 36.0, 48.0, 72.0];

/// Millimetres per typographic point (1 pt = 1/72 inch).
pub const MM_PER_PT: f64 = 25.4 / 72.0;

/// A font size in points as a height in canvas pixels at `scale` (pixels per mm) — the em
/// height to create the font with, so text is drawn at its real printed size on the page.
pub fn pt_to_px(pt: f64, scale: f64) -> f64 {
    pt * MM_PER_PT * scale
}

/// A size as the Size submenu shows it: "12", "10.5".
pub fn format_size(pt: f64) -> String {
    album_designs::format_mm(pt)
}

/// A text area's geometry.
pub fn text_geom(area: &TextAreaRecord) -> Geom {
    Geom { center: (area.center_x_mm, area.center_y_mm), size: (area.width_mm, area.height_mm), rotation_deg: area.rotation_deg }
}

/// `area` with its geometry replaced by `g`.
pub fn with_text_geom(area: &TextAreaRecord, g: Geom) -> TextAreaRecord {
    TextAreaRecord {
        center_x_mm: g.center.0,
        center_y_mm: g.center.1,
        width_mm: g.size.0,
        height_mm: g.size.1,
        rotation_deg: g.rotation_deg,
        ..area.clone()
    }
}

/// The text areas on the page/spread starting at `first_page`, furthest back first (by layer,
/// then creation order) — the order they are painted in.
pub fn text_on_page(areas: &[TextAreaRecord], first_page: i64) -> Vec<&TextAreaRecord> {
    let mut on_page: Vec<&TextAreaRecord> = areas.iter().filter(|a| a.first_page == first_page).collect();
    on_page.sort_by_key(|a| (a.layer, a.id));
    on_page
}

/// The page/spread's text areas as the canvas state machine's shapes.
pub fn text_shapes(areas: &[TextAreaRecord], first_page: i64) -> Vec<Shape> {
    text_on_page(areas, first_page).into_iter().map(|a| Shape { id: a.id, geom: text_geom(a), layer: a.layer }).collect()
}

/// The layer a new text area on `first_page` gets: in front of the page/spread's others.
pub fn next_text_layer(areas: &[TextAreaRecord], first_page: i64) -> i64 {
    text_on_page(areas, first_page).iter().map(|a| a.layer).max().map_or(1, |m| m + 1)
}

/// A new, empty text area drawn as `g` on the page/spread starting at `first_page`, in the
/// default font, in front of the text areas already there.
pub fn new_text_area(album_id: i64, first_page: i64, g: Geom, others: &[TextAreaRecord]) -> TextAreaRecord {
    let blank = TextAreaRecord {
        id: 0,
        guid: String::new(),
        album_id,
        first_page,
        center_x_mm: 0.0,
        center_y_mm: 0.0,
        width_mm: 0.0,
        height_mm: 0.0,
        rotation_deg: 0.0,
        layer: next_text_layer(others, first_page),
        text: String::new(),
        font_face: DEFAULT_FONT_FACE.to_string(),
        font_size_pt: DEFAULT_FONT_SIZE_PT,
        bold: false,
        italic: false,
        underline: false,
        color: 0,
        align: TextAlign::Left.key().to_string(),
    };
    with_text_geom(&blank, g)
}

/// The kind of page/spread the text areas starting at `first_page` sit on in `album`: a spread
/// where two facing pages are shown, else a single page.
pub fn kind_on(album: &AlbumRecord, first_page: i64) -> DesignKind {
    let index = album_layout::spread_index_for_page(first_page, album.page_count, album.double_sided);
    album_designs::kind_for(album_layout::spread_at(index, album.page_count, album.double_sided), album.double_sided)
}

/// `area` scaled with its page from `old_page_mm` to `new_page_mm` (each axis on its own), then
/// kept on the pages of a `kind` page/spread. The font size is left alone: it is a print size.
pub fn rescale_text(area: &TextAreaRecord, kind: DesignKind, old_page_mm: (f64, f64), new_page_mm: (f64, f64)) -> TextAreaRecord {
    let (sx, sy) = (new_page_mm.0 / old_page_mm.0.max(1e-9), new_page_mm.1 / old_page_mm.1.max(1e-9));
    let g = text_geom(area);
    let scaled = Geom { center: (g.center.0 * sx, g.center.1 * sy), size: (g.size.0 * sx, g.size.1 * sy), ..g };
    with_text_geom(area, album_designs::fit_into(&scaled, album_designs::design_extent(kind, new_page_mm)))
}

/// Where the in-place edit box goes while text area `g` is edited: its unrotated rectangle in
/// canvas pixels, centred where the area is (a turned area is edited upright).
pub fn edit_rect_px(g: &Geom, origin: Point, scale: f64) -> PxRect {
    let (cx, cy) = album_designs::mm_to_px(origin, scale, g.center);
    let (w, h) = ((g.size.0 * scale).max(1.0), (g.size.1 * scale).max(1.0));
    let left = (cx - w / 2.0).round() as i32;
    let top = (cy - h / 2.0).round() as i32;
    PxRect { left, top, right: left + w.round() as i32, bottom: top + h.round() as i32 }
}

/// The `DrawTextW` flags that lay text out the way the multi-line edit box does: wrapped at
/// word breaks, `&` shown as itself, and aligned as `align`.
pub fn draw_text_flags(align: TextAlign) -> u32 {
    use winapi::um::winuser::{DT_CENTER, DT_EDITCONTROL, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_WORDBREAK};
    let horizontal = match align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
        TextAlign::Right => DT_RIGHT,
    };
    horizontal | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL
}

/// The edit box style that aligns its text as `align` (`ES_LEFT`/`ES_CENTER`/`ES_RIGHT`, which
/// a multi-line edit box only takes when created — so there is one box per alignment).
pub fn edit_align_style(align: TextAlign) -> u32 {
    use winapi::um::winuser::{ES_CENTER, ES_LEFT, ES_RIGHT};
    match align {
        TextAlign::Left => ES_LEFT,
        TextAlign::Center => ES_CENTER,
        TextAlign::Right => ES_RIGHT,
    }
}

/// A font (`HFONT`) for `area`'s text at `scale` (device units per mm): its face, its size in
/// points at real printed size, and its bold, italic and underline. The caller deletes it.
/// Shared by the canvas (`album_view`) and the PDF export's text outlines (`album_export`).
pub fn create_font(area: &TextAreaRecord, scale: f64) -> winapi::shared::windef::HFONT {
    use winapi::um::wingdi::{CreateFontW, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_BOLD, FW_NORMAL, OUT_DEFAULT_PRECIS};
    let height = pt_to_px(area.font_size_pt, scale).round().max(1.0) as i32;
    let face: Vec<u16> = area.font_face.encode_utf16().take(31).chain(std::iter::once(0)).collect();
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            if area.bold { FW_BOLD } else { FW_NORMAL },
            area.italic as u32,
            area.underline as u32,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }
}

/// Text as the edit box wants it: every line break as CR LF.
pub fn to_edit_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n")
}

// ---- The text area's context menu ----

/// What the text area's context menu (and its keyboard shortcuts) can do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextCommand {
    /// Font... — the standard Font dialog (face, style, size, effects and colour).
    Font,
    /// Size > n — one of `FONT_SIZES`, by index.
    Size(usize),
    Align(TextAlign),
    Bold,
    Italic,
    Underline,
    /// Text Color... — the standard Color dialog.
    Color,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Delete,
}

/// The first menu command id; ids below it are left to the system (0 = menu dismissed).
const FIRST_ID: u32 = 0x100;
/// Where the Size submenu's ids start.
const SIZE_BASE: u32 = 0x200;

/// The menu command id for `command` (`TrackPopupMenu` returns it).
pub fn menu_id(command: TextCommand) -> u32 {
    match command {
        TextCommand::Font => FIRST_ID,
        TextCommand::Align(TextAlign::Left) => FIRST_ID + 1,
        TextCommand::Align(TextAlign::Center) => FIRST_ID + 2,
        TextCommand::Align(TextAlign::Right) => FIRST_ID + 3,
        TextCommand::Bold => FIRST_ID + 4,
        TextCommand::Italic => FIRST_ID + 5,
        TextCommand::Underline => FIRST_ID + 6,
        TextCommand::Color => FIRST_ID + 7,
        TextCommand::Cut => FIRST_ID + 8,
        TextCommand::Copy => FIRST_ID + 9,
        TextCommand::Paste => FIRST_ID + 10,
        TextCommand::SelectAll => FIRST_ID + 11,
        TextCommand::Delete => FIRST_ID + 12,
        TextCommand::Size(i) => SIZE_BASE + i as u32,
    }
}

/// The command a menu id stands for; `None` for 0 (dismissed) or an unknown id.
pub fn command_for_id(id: u32) -> Option<TextCommand> {
    if (SIZE_BASE..SIZE_BASE + FONT_SIZES.len() as u32).contains(&id) {
        return Some(TextCommand::Size((id - SIZE_BASE) as usize));
    }
    [
        TextCommand::Font,
        TextCommand::Align(TextAlign::Left),
        TextCommand::Align(TextAlign::Center),
        TextCommand::Align(TextAlign::Right),
        TextCommand::Bold,
        TextCommand::Italic,
        TextCommand::Underline,
        TextCommand::Color,
        TextCommand::Cut,
        TextCommand::Copy,
        TextCommand::Paste,
        TextCommand::SelectAll,
        TextCommand::Delete,
    ]
    .into_iter()
    .find(|c| menu_id(*c) == id)
}

/// The index in `FONT_SIZES` of the size nearest `pt` within a hundredth of a point (the one
/// the Size submenu checks), if any.
pub fn size_index(pt: f64) -> Option<usize> {
    FONT_SIZES.iter().position(|s| (s - pt).abs() < 0.01)
}

/// `area` with a formatting `command` applied (the commands that change the text area itself;
/// the others leave it as it is).
pub fn apply_format(area: &TextAreaRecord, command: TextCommand) -> TextAreaRecord {
    let mut changed = area.clone();
    match command {
        TextCommand::Size(i) => changed.font_size_pt = FONT_SIZES.get(i).copied().unwrap_or(area.font_size_pt),
        TextCommand::Align(align) => changed.align = align.key().to_string(),
        TextCommand::Bold => changed.bold = !area.bold,
        TextCommand::Italic => changed.italic = !area.italic,
        TextCommand::Underline => changed.underline = !area.underline,
        _ => {}
    }
    changed
}

/// Whether the edit box should ignore a typed character: the control characters Ctrl+letters
/// produce that it has no use for (they would beep or show as boxes, e.g. Ctrl+B's), keeping
/// Backspace, Tab, Enter and the clipboard/undo keys Ctrl+C, Ctrl+V, Ctrl+X and Ctrl+Z.
pub fn swallows_char(c: u32) -> bool {
    const KEPT: [u32; 8] = [0x08, 0x09, 0x0A, 0x0D, 0x03, 0x16, 0x18, 0x1A];
    (c < 0x20 && !KEPT.contains(&c)) || c == 0x7F
}

/// A Font dialog's point size from its `iPointSize` (tenths of a point).
pub fn points_from_tenths(tenths: i32) -> f64 {
    (tenths.max(10) as f64) / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: (f64, f64) = (210.0, 297.0);

    fn text(id: i64, first_page: i64, layer: i64) -> TextAreaRecord {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 10.0), rotation_deg: 0.0 };
        TextAreaRecord { id, layer, ..new_text_area(1, first_page, g, &[]) }
    }

    fn album(page_count: i64, double_sided: bool) -> AlbumRecord {
        AlbumRecord {
            id: 1,
            guid: String::new(),
            collection_id: 1,
            name: String::new(),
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

    #[test]
    fn alignment_round_trips_through_its_key() {
        for align in TextAlign::ALL {
            assert_eq!(TextAlign::from_key(align.key()), align);
        }
        assert_eq!(TextAlign::from_key("justify"), TextAlign::Left);
    }

    #[test]
    fn seventy_two_points_is_one_inch() {
        assert!((pt_to_px(72.0, 1.0) - 25.4).abs() < 1e-9);
        assert!((pt_to_px(12.0, 3.0) - 12.7).abs() < 1e-9);
    }

    #[test]
    fn sizes_are_shown_without_trailing_zeros() {
        assert_eq!(format_size(12.0), "12");
        assert_eq!(format_size(10.5), "10.5");
    }

    #[test]
    fn a_new_text_area_is_empty_in_the_default_font_and_in_front() {
        let g = Geom { center: (30.0, 40.0), size: (60.0, 20.0), rotation_deg: 0.0 };
        let others = [text(1, 2, 4), text(2, 3, 9)];
        let area = new_text_area(7, 2, g, &others);
        assert_eq!((area.album_id, area.first_page), (7, 2));
        assert_eq!(text_geom(&area), g);
        assert_eq!(area.text, "");
        assert_eq!((area.font_face.as_str(), area.font_size_pt), (DEFAULT_FONT_FACE, DEFAULT_FONT_SIZE_PT));
        assert_eq!(TextAlign::from_key(&area.align), TextAlign::Left);
        assert_eq!(area.layer, 5, "in front of the other text on page 2 only");
        assert_eq!(new_text_area(7, 1, g, &others).layer, 1);
    }

    #[test]
    fn only_the_page_s_text_is_shown_furthest_back_first() {
        let areas = [text(1, 2, 3), text(2, 4, 1), text(3, 2, 1), text(4, 2, 3)];
        let ids: Vec<i64> = text_on_page(&areas, 2).iter().map(|a| a.id).collect();
        assert_eq!(ids, vec![3, 1, 4]);
        let shapes = text_shapes(&areas, 2);
        assert_eq!(shapes.iter().map(|s| s.id).collect::<Vec<_>>(), vec![3, 1, 4]);
        assert_eq!(shapes[0].geom, text_geom(&areas[2]));
    }

    #[test]
    fn the_kind_follows_the_page_spread_the_text_is_on() {
        let book = album(5, true);
        assert_eq!(kind_on(&book, 1), DesignKind::Page, "the front page");
        assert_eq!(kind_on(&book, 2), DesignKind::Spread);
        assert_eq!(kind_on(&album(5, false), 2), DesignKind::Page);
    }

    #[test]
    fn rescaling_scales_the_geometry_but_not_the_font() {
        let area = TextAreaRecord { font_size_pt: 18.0, ..text(1, 1, 1) };
        let letter = (215.9, 279.4);
        let scaled = rescale_text(&area, DesignKind::Page, A4, (105.0, 148.5));
        let g = text_geom(&scaled);
        assert!((g.center.0 - 25.0).abs() < 1e-9 && (g.center.1 - 25.0).abs() < 1e-9);
        assert!((g.size.0 - 20.0).abs() < 1e-9 && (g.size.1 - 5.0).abs() < 1e-9);
        assert_eq!(scaled.font_size_pt, 18.0);
        assert_eq!(rescale_text(&area, DesignKind::Page, A4, letter).text, area.text);
    }

    #[test]
    fn the_edit_box_covers_the_unrotated_area() {
        let g = Geom { center: (20.0, 10.0), size: (30.0, 8.0), rotation_deg: 45.0 };
        let r = edit_rect_px(&g, (100.0, 50.0), 2.0);
        assert_eq!(r, PxRect { left: 110, top: 62, right: 170, bottom: 78 });
    }

    #[test]
    fn text_is_drawn_and_edited_with_its_alignment() {
        use winapi::um::winuser::{DT_CENTER, DT_RIGHT, DT_WORDBREAK, ES_CENTER, ES_LEFT, ES_RIGHT};
        assert_eq!(draw_text_flags(TextAlign::Center) & DT_CENTER, DT_CENTER);
        assert_eq!(draw_text_flags(TextAlign::Right) & DT_RIGHT, DT_RIGHT);
        assert_eq!(draw_text_flags(TextAlign::Left) & (DT_CENTER | DT_RIGHT), 0);
        assert!(TextAlign::ALL.iter().all(|a| draw_text_flags(*a) & DT_WORDBREAK != 0));
        assert_eq!(
            TextAlign::ALL.map(edit_align_style),
            [ES_LEFT, ES_CENTER, ES_RIGHT]
        );
    }

    #[test]
    fn edit_text_uses_crlf_line_breaks() {
        assert_eq!(to_edit_text("a\nb\r\nc\rd"), "a\r\nb\r\nc\r\nd");
    }

    #[test]
    fn every_menu_command_round_trips_through_its_id() {
        let mut commands = vec![
            TextCommand::Font,
            TextCommand::Bold,
            TextCommand::Italic,
            TextCommand::Underline,
            TextCommand::Color,
            TextCommand::Cut,
            TextCommand::Copy,
            TextCommand::Paste,
            TextCommand::SelectAll,
            TextCommand::Delete,
        ];
        commands.extend(TextAlign::ALL.map(TextCommand::Align));
        commands.extend((0..FONT_SIZES.len()).map(TextCommand::Size));
        let mut ids: Vec<u32> = commands.iter().map(|c| menu_id(*c)).collect();
        for command in &commands {
            assert_eq!(command_for_id(menu_id(*command)), Some(*command));
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), commands.len(), "ids are unique");
        assert!(ids.iter().all(|id| *id != 0));
        assert_eq!(command_for_id(0), None);
        assert_eq!(command_for_id(SIZE_BASE + FONT_SIZES.len() as u32), None);
    }

    #[test]
    fn the_current_size_is_found_in_the_size_list() {
        assert_eq!(size_index(12.0), Some(4));
        assert_eq!(size_index(13.0), None);
    }

    #[test]
    fn formatting_commands_change_the_text_area() {
        let area = text(1, 1, 1);
        assert_eq!(apply_format(&area, TextCommand::Size(0)).font_size_pt, FONT_SIZES[0]);
        assert_eq!(apply_format(&area, TextCommand::Align(TextAlign::Right)).align, "right");
        assert!(apply_format(&area, TextCommand::Bold).bold);
        assert!(!apply_format(&apply_format(&area, TextCommand::Bold), TextCommand::Bold).bold, "Bold toggles");
        assert!(apply_format(&area, TextCommand::Italic).italic);
        assert!(apply_format(&area, TextCommand::Underline).underline);
        assert_eq!(apply_format(&area, TextCommand::Copy), area);
    }

    #[test]
    fn stray_control_characters_are_not_typed() {
        assert!(swallows_char(0x02), "Ctrl+B");
        assert!(swallows_char(0x01), "Ctrl+A is Select All, not a character");
        assert!(swallows_char(0x1B), "Esc");
        assert!(swallows_char(0x7F), "Ctrl+Backspace");
        for kept in [0x08, 0x09, 0x0D, 0x03, 0x16, 0x18, 0x1A] {
            assert!(!swallows_char(kept), "{kept:#x}");
        }
        assert!(!swallows_char('a' as u32));
    }

    #[test]
    fn font_dialog_sizes_are_in_tenths_of_a_point() {
        assert_eq!(points_from_tenths(120), 12.0);
        assert_eq!(points_from_tenths(105), 10.5);
        assert_eq!(points_from_tenths(0), 1.0);
    }
}
