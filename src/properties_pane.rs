use chrono::NaiveDateTime;

use crate::collection_tree::TreeNodeKind;
use crate::db::models::{AlbumRecord, CollectionRecord, EventSummary, EventType, ImageRecord};

/// Which page the main window's right-hand Properties pane shows. Exactly one is visible at a
/// time, chosen from the Library tree's current selection by `page_for`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PropertiesPage {
    /// Source Directory, File Types, Link RAW+JPG, and the Event Gaps/Distance thresholds.
    Project,
    /// A top-level directory (or one of its File Type leaves): counts plus Explorer/Image
    /// List/View Images actions.
    Directory,
    /// One event: its editable title/notes plus View Images/Previous/Next.
    Event,
    /// One collection: its details plus Edit/View/Export/Delete.
    Collection,
    /// The Events root or an event-type node: per-type counts plus Generate Events.
    EventsSummary,
    /// The Collections root: collection count plus Add Collection.
    CollectionsSummary,
    /// One album: its collection and settings plus Open Album/Delete.
    Album,
    /// The Albums root: album count plus how to create one.
    AlbumsSummary,
}

impl PropertiesPage {
    /// Every page, in the order they're built — `App::show_properties_page` hides every entry
    /// here except the one being shown.
    pub const ALL: [PropertiesPage; 8] = [
        PropertiesPage::Project,
        PropertiesPage::Directory,
        PropertiesPage::Event,
        PropertiesPage::Collection,
        PropertiesPage::EventsSummary,
        PropertiesPage::CollectionsSummary,
        PropertiesPage::Album,
        PropertiesPage::AlbumsSummary,
    ];
}

/// The Properties page for a selected Library tree node. A File Type leaf shares its
/// directory's page (scoped to that type), and an event-type node shares the Events root's.
pub fn page_for(kind: TreeNodeKind) -> PropertiesPage {
    match kind {
        TreeNodeKind::Project => PropertiesPage::Project,
        TreeNodeKind::Directory | TreeNodeKind::FileType => PropertiesPage::Directory,
        TreeNodeKind::Event(_) => PropertiesPage::Event,
        TreeNodeKind::Collection(_) => PropertiesPage::Collection,
        TreeNodeKind::EventsRoot | TreeNodeKind::EventType => PropertiesPage::EventsSummary,
        TreeNodeKind::CollectionsRoot => PropertiesPage::CollectionsSummary,
        TreeNodeKind::Album(_) => PropertiesPage::Album,
        TreeNodeKind::AlbumsRoot => PropertiesPage::AlbumsSummary,
    }
}

/// "1 photo" / "N photos".
pub fn photo_count_text(count: i64) -> String {
    if count == 1 {
        "1 photo".to_string()
    } else {
        format!("{count} photos")
    }
}

/// The Directory page's heading: the directory name, or `dir/type` for a File Type leaf — the
/// same naming the Image List tab uses (`context_tabs::tab_title`).
pub fn directory_heading(dir_name: &str, image_type: Option<&str>) -> String {
    crate::context_tabs::tab_title(dir_name, image_type)
}

/// The Directory page's details: the total photo count, then one `type: n` line per enabled
/// File Type — or, for a File Type leaf (`image_type` set), just that type's count.
pub fn directory_details(type_counts: &[(&str, i64)], image_type: Option<&str>) -> String {
    let shown: Vec<&(&str, i64)> = match image_type {
        Some(ext) => type_counts.iter().filter(|(t, _)| *t == ext).collect(),
        None => type_counts.iter().collect(),
    };
    let total: i64 = shown.iter().map(|(_, count)| count).sum();
    let mut lines = vec![photo_count_text(total)];
    if image_type.is_none() {
        lines.extend(shown.iter().map(|(ext, count)| format!("{ext}: {count}")));
    }
    lines.join("\r\n")
}

/// The earliest and latest `corrected_date_taken` among `images` — the span an event covers.
/// `None` when no photo has a date yet (Generate MetaData not run).
pub fn date_span(images: &[ImageRecord]) -> Option<(NaiveDateTime, NaiveDateTime)> {
    let mut dates = images.iter().filter_map(|i| i.corrected_date_taken);
    let first = dates.next()?;
    Some(dates.fold((first, first), |(lo, hi), d| (lo.min(d), hi.max(d))))
}

/// A date span as one line: `2024-05-01 10:00 \u{2013} 12:30` within a single day, or both full
/// timestamps when it crosses midnight. Empty when there's no span.
pub fn format_date_span(span: Option<(NaiveDateTime, NaiveDateTime)>) -> String {
    match span {
        None => String::new(),
        Some((start, end)) if start.date() == end.date() => {
            format!("{} \u{2013} {}", start.format("%Y-%m-%d %H:%M"), end.format("%H:%M"))
        }
        Some((start, end)) => format!("{} \u{2013} {}", start.format("%Y-%m-%d %H:%M"), end.format("%Y-%m-%d %H:%M")),
    }
}

/// The Event page's details: the event's type, photo count, and the time span its photos cover.
pub fn event_details(event_type: EventType, images: &[ImageRecord]) -> String {
    let mut lines = vec![event_type.to_string(), photo_count_text(images.len() as i64)];
    let span = format_date_span(date_span(images));
    if !span.is_empty() {
        lines.push(span);
    }
    lines.join("\r\n")
}

/// The Collection page's details: photo count, shortcut key, whether it's the project's default
/// collection, and its description.
pub fn collection_details(collection: &CollectionRecord, photo_count: i64, is_default: bool) -> String {
    let mut lines = vec![photo_count_text(photo_count), format!("Shortcut key: {}", collection.shortcut.to_uppercase())];
    if is_default {
        lines.push("Default collection".to_string());
    }
    if !collection.description.is_empty() {
        lines.push(String::new());
        lines.push(collection.description.clone());
    }
    lines.join("\r\n")
}

/// The Events page's details: the total event count, then one `type: n` line per type that has
/// events — or a hint to run Generate Events when there are none yet.
pub fn events_summary(events: &[EventSummary]) -> String {
    if events.is_empty() {
        return "No events yet. Run Generate Events to group photos by time and place.".to_string();
    }
    let mut lines = vec![format!("{} events", events.len())];
    for node in crate::event_tree::build(events) {
        lines.push(node.label);
    }
    lines.join("\r\n")
}

/// The Collections page's details: how many collections exist, or a hint to add one.
pub fn collections_summary(collection_count: usize) -> String {
    match collection_count {
        0 => "No collections yet. Run Generate MetaData to create the default collection.".to_string(),
        1 => "1 collection".to_string(),
        n => format!("{n} collections"),
    }
}

/// The Album page's details: the collection it was made from, its page settings, the defaults
/// new photo areas start with, and whether they are locked (the Album window's padlock).
pub fn album_details(album: &AlbumRecord, collection_name: &str) -> String {
    use crate::album_layout::{album_paper, format_margin, paper_label, Orientation};
    let paper = album_paper(album);
    let orientation = match Orientation::from_key(&album.orientation) {
        Orientation::Landscape => "Landscape",
        Orientation::Portrait => "Portrait",
    };
    let pages = if album.page_count == 1 { "1 page".to_string() } else { format!("{} pages", album.page_count) };
    let limit = if album.page_limit.is_none() { " (no limit)" } else { "" };
    let sides = if album.double_sided { "Double-sided" } else { "Single-sided" };
    [
        format!("Collection: {collection_name}"),
        format!("Paper: {}, {orientation}", paper_label(&paper)),
        format!("Safe margin: {} mm", format_margin(album.margin_mm)),
        format!("{pages}{limit}, {sides}"),
        format!(
            "New photo areas: {} mm border, {} mm corner radius",
            crate::album_designs::format_mm(album.default_border_width_mm),
            crate::album_designs::format_mm(album.default_corner_radius_mm)
        ),
        format!("Settings: {}", if album.settings_locked { "Locked" } else { "Unlocked" }),
    ]
    .join("\r\n")
}

/// The Albums page's details: how many albums exist, or how to create one.
pub fn albums_summary(album_count: usize) -> String {
    match album_count {
        0 => "No albums yet. Right-click a collection and choose Create Album.".to_string(),
        1 => "1 album".to_string(),
        n => format!("{n} albums"),
    }
}

/// The main window's status bar text: what's running in the background when something is
/// (a scan or metadata read has the database checked out, so counts aren't available then),
/// otherwise the open project's photo/event/collection counts, or "Ready" with no database.
pub fn status_text(counts: Option<(i64, usize, usize)>, activity: Option<&str>) -> String {
    if let Some(activity) = activity {
        return activity.to_string();
    }
    match counts {
        Some((photos, events, collections)) => format!(
            "{} \u{b7} {events} event{} \u{b7} {collections} collection{}",
            photo_count_text(photos),
            if events == 1 { "" } else { "s" },
            if collections == 1 { "" } else { "s" },
        ),
        None => "Ready".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn album() -> AlbumRecord {
        AlbumRecord {
            id: 1,
            guid: "g".to_string(),
            collection_id: 1,
            name: "Trip".to_string(),
            paper_size: "A4".to_string(),
            orientation: "portrait".to_string(),
            margin_mm: 10.0,
            page_count: 3,
            page_limit: None,
            double_sided: true,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
            paper: None,
        }
    }

    #[test]
    fn album_details_list_the_collection_and_page_settings() {
        assert_eq!(
            album_details(&album(), "Rome"),
            "Collection: Rome\r\nPaper: A4 (210 \u{d7} 297 mm), Portrait\r\nSafe margin: 10 mm\r\n3 pages (no limit), Double-sided\r\nNew photo areas: 0 mm border, 0 mm corner radius\r\nSettings: Unlocked"
        );
    }

    #[test]
    fn album_details_show_the_photo_area_defaults() {
        let set = AlbumRecord { default_border_width_mm: 1.5, default_corner_radius_mm: 4.0, ..album() };
        assert!(album_details(&set, "Rome").contains("\r\nNew photo areas: 1.5 mm border, 4 mm corner radius\r\n"));
    }

    #[test]
    fn album_details_show_locked_settings() {
        let locked = AlbumRecord { settings_locked: true, ..album() };
        assert!(album_details(&locked, "Rome").ends_with("\r\nSettings: Locked"));
    }

    #[test]
    fn album_details_show_a_fixed_page_count_and_single_sided() {
        let fixed = AlbumRecord {
            page_limit: Some(1),
            page_count: 1,
            double_sided: false,
            orientation: "landscape".to_string(),
            ..album()
        };
        assert!(album_details(&fixed, "Rome").ends_with("Landscape\r\nSafe margin: 10 mm\r\n1 page, Single-sided\r\nNew photo areas: 0 mm border, 0 mm corner radius\r\nSettings: Unlocked"));
    }

    #[test]
    fn albums_summary_counts_or_hints() {
        assert_eq!(albums_summary(0), "No albums yet. Right-click a collection and choose Create Album.");
        assert_eq!(albums_summary(1), "1 album");
        assert_eq!(albums_summary(4), "4 albums");
    }

    #[test]
    fn status_text_prefers_the_running_activity() {
        assert_eq!(status_text(Some((5, 1, 1)), Some("Scanning")), "Scanning");
    }

    #[test]
    fn status_text_lists_counts_or_ready() {
        assert_eq!(status_text(Some((645, 12, 3)), None), "645 photos \u{b7} 12 events \u{b7} 3 collections");
        assert_eq!(status_text(Some((1, 1, 1)), None), "1 photo \u{b7} 1 event \u{b7} 1 collection");
        assert_eq!(status_text(None, None), "Ready");
    }

    fn at(day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 5, day).unwrap().and_hms_opt(hour, minute, 0).unwrap()
    }

    fn image(date: Option<NaiveDateTime>) -> ImageRecord {
        ImageRecord { corrected_date_taken: date, ..Default::default() }
    }

    #[test]
    fn page_for_maps_every_node_kind() {
        assert_eq!(page_for(TreeNodeKind::Project), PropertiesPage::Project);
        assert_eq!(page_for(TreeNodeKind::Directory), PropertiesPage::Directory);
        assert_eq!(page_for(TreeNodeKind::FileType), PropertiesPage::Directory);
        assert_eq!(page_for(TreeNodeKind::Event(3)), PropertiesPage::Event);
        assert_eq!(page_for(TreeNodeKind::Collection(2)), PropertiesPage::Collection);
        assert_eq!(page_for(TreeNodeKind::EventsRoot), PropertiesPage::EventsSummary);
        assert_eq!(page_for(TreeNodeKind::EventType), PropertiesPage::EventsSummary);
        assert_eq!(page_for(TreeNodeKind::CollectionsRoot), PropertiesPage::CollectionsSummary);
        assert_eq!(page_for(TreeNodeKind::Album(4)), PropertiesPage::Album);
        assert_eq!(page_for(TreeNodeKind::AlbumsRoot), PropertiesPage::AlbumsSummary);
    }

    #[test]
    fn photo_count_text_is_singular_for_one() {
        assert_eq!(photo_count_text(1), "1 photo");
        assert_eq!(photo_count_text(0), "0 photos");
        assert_eq!(photo_count_text(12), "12 photos");
    }

    #[test]
    fn directory_details_lists_every_type_for_a_directory() {
        assert_eq!(directory_details(&[("jpg", 400), ("cr2", 12)], None), "412 photos\r\njpg: 400\r\ncr2: 12");
    }

    #[test]
    fn directory_details_shows_only_the_selected_type_for_a_file_type_leaf() {
        assert_eq!(directory_details(&[("jpg", 400), ("cr2", 12)], Some("cr2")), "12 photos");
    }

    #[test]
    fn directory_heading_matches_the_image_list_tab_title() {
        assert_eq!(directory_heading("50D", None), "50D");
        assert_eq!(directory_heading("50D", Some("jpg")), "50D/jpg");
    }

    #[test]
    fn date_span_ignores_undated_photos() {
        let images = [image(Some(at(1, 12, 0))), image(None), image(Some(at(1, 10, 0)))];
        assert_eq!(date_span(&images), Some((at(1, 10, 0), at(1, 12, 0))));
        assert_eq!(date_span(&[image(None)]), None);
    }

    #[test]
    fn format_date_span_shortens_a_same_day_end_time() {
        assert_eq!(format_date_span(Some((at(1, 10, 0), at(1, 12, 30)))), "2024-05-01 10:00 \u{2013} 12:30");
    }

    #[test]
    fn format_date_span_shows_both_dates_across_midnight() {
        assert_eq!(format_date_span(Some((at(1, 23, 0), at(2, 1, 0)))), "2024-05-01 23:00 \u{2013} 2024-05-02 01:00");
        assert_eq!(format_date_span(None), "");
    }

    #[test]
    fn event_details_include_type_count_and_span() {
        let images = [image(Some(at(1, 10, 0))), image(Some(at(1, 11, 0)))];
        assert_eq!(event_details(EventType::Session, &images), "Session\r\n2 photos\r\n2024-05-01 10:00 \u{2013} 11:00");
    }

    #[test]
    fn event_details_omit_the_span_when_no_photo_is_dated() {
        assert_eq!(event_details(EventType::TightBurst, &[image(None)]), "Tight Burst\r\n1 photo");
    }

    #[test]
    fn collection_details_mark_the_default_and_append_the_description() {
        let collection = CollectionRecord {
            id: 1,
            name: "All".to_string(),
            description: "Everything".to_string(),
            shortcut: "d".to_string(),
            current_img: None,
        };
        assert_eq!(
            collection_details(&collection, 5, true),
            "5 photos\r\nShortcut key: D\r\nDefault collection\r\n\r\nEverything"
        );
    }

    #[test]
    fn events_summary_counts_per_type_or_hints_when_empty() {
        assert!(events_summary(&[]).starts_with("No events yet"));
        let events = [
            EventSummary { id: 1, event_type: EventType::Session, title: "3".to_string(), image_count: 3 },
            EventSummary { id: 2, event_type: EventType::Session, title: "2".to_string(), image_count: 2 },
        ];
        assert_eq!(events_summary(&events), "2 events\r\nSession (2)");
    }

    #[test]
    fn collections_summary_pluralizes() {
        assert!(collections_summary(0).starts_with("No collections yet"));
        assert_eq!(collections_summary(1), "1 collection");
        assert_eq!(collections_summary(3), "3 collections");
    }
}
