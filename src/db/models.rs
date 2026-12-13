use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};

/// The singleton `project_settings` row.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectSettings {
    pub project_name: String,
    pub date_begin: Option<NaiveDate>,
    pub date_end: Option<NaiveDate>,
    pub author: String,
    pub last_scan: Option<DateTime<Utc>>,
}

/// A row in the `images` table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImageRecord {
    pub key: String,
    pub path: String,
    pub image_type: String,
    /// The top-level directory (`directories.dir_name`) this image lives under.
    /// `None` if the image sits directly in the project root.
    pub toplevel_dir: Option<String>,
    pub date_taken: Option<NaiveDateTime>,
    /// The date/time actually used for ordering, Generate Events clustering, and display —
    /// seeded from `date_taken` by Generate MetaData (see `db::images::update_metadata`) and,
    /// unlike `date_taken`, independently correctable later without losing the original EXIF
    /// value.
    pub corrected_date_taken: Option<NaiveDateTime>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub exposure_time: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length: Option<f64>,
    /// Decimal degrees (WGS84), signed — north/east positive.
    pub gps_latitude: Option<f64>,
    pub gps_longitude: Option<f64>,
    /// Meters, signed — below sea level negative.
    pub gps_altitude: Option<f64>,
    /// When EXIF metadata extraction was last attempted for this row (regardless of
    /// whether any tag was found). `None` means Generate MetaData hasn't processed
    /// it yet — this is the marker `list_images_pending_metadata` filters on.
    pub metadata_read_at: Option<NaiveDateTime>,
    /// The `key` of this image's linked RAW/compressed sibling (same directory, same
    /// filename stem), when "Link RAW and compressed images" has paired it — set on both
    /// sides of a pair. `None` when unlinked. See `crate::raw_linking::pair_raw_with_compressed`.
    pub linked_key: Option<String>,
    /// Degrees clockwise (0/90/180/270) the Image Viewer's Rotate button has rotated this
    /// photo, wrapping back to 0 past 270. `None` means no rotation has ever been applied.
    pub rotation: Option<i32>,
    /// Simplest Color Balance low/high clip points (0-255) the Image Viewer's Auto Correct
    /// button computed for this photo, one pair per RGB channel. `None` (on any of the seven,
    /// `color_blend` included) means Auto Correct has never been run — see
    /// `color_correction::from_record`.
    pub color_black_r: Option<u8>,
    pub color_black_g: Option<u8>,
    pub color_black_b: Option<u8>,
    pub color_white_r: Option<u8>,
    pub color_white_g: Option<u8>,
    pub color_white_b: Option<u8>,
    /// How strongly the Simplest Color Balance stretch above is applied, from `0.0` (original
    /// pixels) to `1.0` (the full stretch) — the Image Viewer's Blend slider. Defaults to
    /// `color_correction::DEFAULT_BLEND` for a freshly computed correction; `None` under the
    /// same all-or-nothing rule as the six columns above.
    pub color_blend: Option<f64>,
}

/// A row in the `directories` table.
#[derive(Debug, Clone, PartialEq)]
pub struct DirectoryRecord {
    pub dir_name: String,
    pub author: String,
    pub camera_type: String,
}

/// The clustering granularity an `events` row was generated at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventType {
    TightBurst,
    Session,
    MultiHour,
}

impl std::fmt::Display for EventType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            EventType::TightBurst => "Tight Burst",
            EventType::Session => "Session",
            EventType::MultiHour => "Multi-hour",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseEventTypeError(String);

impl std::fmt::Display for ParseEventTypeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "not a valid EventType: {:?}", self.0)
    }
}

impl std::str::FromStr for EventType {
    type Err = ParseEventTypeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "Tight Burst" => Ok(EventType::TightBurst),
            "Session" => Ok(EventType::Session),
            "Multi-hour" => Ok(EventType::MultiHour),
            other => Err(ParseEventTypeError(other.to_string())),
        }
    }
}

/// A row in the `events` table, as loaded for the events-browsing UI (an event tab's
/// title input, notes box, and photo table).
#[derive(Debug, Clone, PartialEq)]
pub struct EventRecord {
    pub id: i64,
    pub event_type: EventType,
    pub title: String,
    pub notes: String,
}

/// One `events` row plus its photo count, as listed for the Left Navigation tree's
/// Events node — grouping into per-type tree nodes happens in `crate::event_tree`,
/// not here.
#[derive(Debug, Clone, PartialEq)]
pub struct EventSummary {
    pub id: i64,
    pub event_type: EventType,
    pub title: String,
    pub image_count: i64,
}

/// A row in the `collections` table, as listed for the Left Navigation tree's
/// Collections node and the Image Viewer's per-collection toggle buttons.
#[derive(Debug, Clone, PartialEq)]
pub struct CollectionRecord {
    pub id: i64,
    pub name: String,
    pub description: String,
    /// The single-character key assigned to this collection (e.g. `"d"` for the
    /// default collection), shown as an Image Viewer button's label.
    pub shortcut: String,
    /// The `key` of the photo the Image Viewer should resume on when this collection is
    /// next opened. `None` means either nothing has been viewed yet, or the last-viewed
    /// photo was the first one in the (date-sorted) list — both cases start at index 0, so
    /// there's no need to distinguish them. See `image_viewer::start_index_for_current_img`.
    pub current_img: Option<String>,
}

/// A row in the `album_designs` table: one page or spread layout of an album, which any number
/// of the album's pages/spreads may select. `kind` is `"page"` (one page) or `"spread"` (two
/// facing pages), as `crate::album_designs::DesignKind` parses it. `name` is what the Designs
/// strip shows (renamable); `is_default` marks the album's Default Page / Default Spread, which
/// new pages use and which can't be deleted.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DesignRecord {
    pub id: i64,
    pub guid: String,
    pub album_id: i64,
    pub kind: String,
    pub name: String,
    pub is_default: bool,
}

/// A row in the `album_design_areas` table: one photo area of a design, a rectangle in mm
/// measured from the design's top-left (its centre, size and rotation about the centre).
/// `layer` runs 1 (furthest back) to 100; `letter_order` is 0 for A, 1 for B, and so on.
#[derive(Debug, Clone, PartialEq)]
pub struct DesignAreaRecord {
    pub id: i64,
    pub guid: String,
    pub design_id: i64,
    pub center_x_mm: f64,
    pub center_y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub rotation_deg: f64,
    pub layer: i64,
    pub letter_order: i64,
    /// How far the area's corners are rounded, in mm (0 = square corners).
    pub corner_radius_mm: f64,
    /// The border's width in mm, drawn inside the area's edge (0 = no border).
    pub border_width_mm: f64,
    /// The border's colour as 0xRRGGBB (0 = black).
    pub border_color: u32,
}

/// A row in the `album_settings` table: one photo album laid out from a collection's photos.
/// `guid` is a stable, globally unique id for the album, so later album features (page
/// layouts, exports) can refer to it independently of the row id. Paper size and orientation
/// are stored as the string keys `crate::album_layout` parses (`"A4"`, `"portrait"`).
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumRecord {
    pub id: i64,
    pub guid: String,
    pub collection_id: i64,
    pub name: String,
    pub paper_size: String,
    pub orientation: String,
    pub margin_mm: f64,
    /// How many pages the album has right now (at least 1). Grows by the "+" page-flip
    /// control while `page_limit` is `None`, and equals `page_limit` while it is set.
    pub page_count: i64,
    /// The Pages setting: `None` is "*" (no limit), `Some(n)` a fixed number of pages.
    pub page_limit: Option<i64>,
    pub double_sided: bool,
    /// The first page of the spread last shown, so reopening the album resumes there.
    pub current_page: i64,
    /// The padlock: while set, Paper size, Orientation, Safe margin, Pages, Double-sided and the
    /// two photo-area defaults can't be changed (changing them reshapes the designs). Name stays
    /// editable.
    pub settings_locked: bool,
    /// The border width (mm) a newly drawn photo area starts with; 0 for no border.
    pub default_border_width_mm: f64,
    /// The corner radius (mm) a newly drawn photo area starts with; 0 for square corners.
    pub default_corner_radius_mm: f64,
    /// The album's own copy of the paper it's on (its `key` is `paper_size`), so it renders and
    /// exports without the central settings database. `None` only for an album from before these
    /// copies, until `ProjectDb::open` fills it in.
    pub paper: Option<PaperSize>,
}

/// A paper size from the central settings database (Edit > Paper Sizes...), copied onto each
/// album that uses it. Portrait: `width_mm <= height_mm`.
#[derive(Debug, Clone, PartialEq)]
pub struct PaperSize {
    /// What `album_settings.paper_size` stores: a standard size's key ("A4", "LETTER") or, for
    /// one the user added, `"custom:"` and a GUID.
    pub key: String,
    pub name: String,
    pub width_mm: f64,
    pub height_mm: f64,
}

/// A text area on one page/spread of an album (`album_text_areas`) — not part of any design.
/// Its formatting applies to the whole text.
#[derive(Debug, Clone, PartialEq)]
pub struct TextAreaRecord {
    pub id: i64,
    pub guid: String,
    pub album_id: i64,
    /// The page/spread it sits on (its first page); the geometry is in that page/spread's
    /// design coordinates, like a photo area's.
    pub first_page: i64,
    pub center_x_mm: f64,
    pub center_y_mm: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub rotation_deg: f64,
    /// Order among the page/spread's text areas; higher is in front.
    pub layer: i64,
    pub text: String,
    pub font_face: String,
    pub font_size_pt: f64,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    /// The text colour as 0xRRGGBB (0 = black).
    pub color: u32,
    /// `"left"`, `"center"` or `"right"` (`crate::album_text::TextAlign`).
    pub align: String,
}

/// A photo placed in a photo area on one page/spread (`album_area_photos`): the page/spread's
/// first page, the area and the image (`images.key`), and which part of it shows: `crop_zoom`
/// (1 = just covering the area) and the visible part's centre `crop_x`/`crop_y` as fractions
/// of the photo's width and height.
#[derive(Debug, Clone, PartialEq)]
pub struct AreaPhotoRecord {
    pub first_page: i64,
    pub area_id: i64,
    pub image_key: String,
    pub crop_zoom: f64,
    pub crop_x: f64,
    pub crop_y: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_type_round_trips_through_its_string_form() {
        for event_type in [EventType::TightBurst, EventType::Session, EventType::MultiHour] {
            assert_eq!(event_type.to_string().parse::<EventType>().unwrap(), event_type);
        }
    }

    #[test]
    fn event_type_rejects_an_unknown_string() {
        assert!("Nonsense".parse::<EventType>().is_err());
    }
}
