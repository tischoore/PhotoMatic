//! The `album_settings` table: one row per photo album, each tied to the collection it was
//! created from and identified by a GUID for later album features to refer to.

use rusqlite::{Connection, OptionalExtension};

use super::models::{AlbumRecord, PaperSize};
use super::DbError;

const ALBUM_COLUMNS: &str =
    "id, guid, collection_id, name, paper_size, orientation, margin_mm, page_count, page_limit, double_sided, current_page, settings_locked, \
     default_border_width_mm, default_corner_radius_mm, paper_name, paper_width_mm, paper_height_mm";

fn map_album_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AlbumRecord> {
    Ok(AlbumRecord {
        id: row.get(0)?,
        guid: row.get(1)?,
        collection_id: row.get(2)?,
        name: row.get(3)?,
        paper_size: row.get(4)?,
        orientation: row.get(5)?,
        margin_mm: row.get(6)?,
        page_count: row.get(7)?,
        page_limit: row.get(8)?,
        double_sided: row.get(9)?,
        current_page: row.get(10)?,
        settings_locked: row.get(11)?,
        default_border_width_mm: row.get(12)?,
        default_corner_radius_mm: row.get(13)?,
        paper: paper_from_columns(row.get(4)?, row.get(14)?, row.get(15)?, row.get(16)?),
    })
}

/// The album's own copy of its paper from its columns, when all three are set.
fn paper_from_columns(key: String, name: Option<String>, width_mm: Option<f64>, height_mm: Option<f64>) -> Option<PaperSize> {
    Some(PaperSize { key, name: name?, width_mm: width_mm?, height_mm: height_mm? })
}

/// Gives every album without its own copy of its paper (from before these copies) the standard
/// paper its key names, or A4 — so an older project renders the same whatever paper sizes the
/// central database has. Run once on the upgrade (`ProjectDb::open`).
pub fn fill_in_paper_copies(conn: &Connection) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction()?;
    for album in list_albums(&tx)?.into_iter().filter(|a| a.paper.is_none()) {
        let paper = crate::paper_defaults::default_for_key(&album.paper_size).unwrap_or_else(crate::paper_defaults::default_paper);
        tx.execute(
            "UPDATE album_settings SET paper_size = ?2, paper_name = ?3, paper_width_mm = ?4, paper_height_mm = ?5 WHERE id = ?1",
            rusqlite::params![album.id, paper.key, paper.name, paper.width_mm, paper.height_mm],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// A GUID's standard lower-case, hyphenated text form, e.g.
/// `"6b29fc40-ca47-1067-b31d-00dd010662da"`, which is how `album_settings.guid` stores it.
pub fn format_guid(guid: &winapi::shared::guiddef::GUID) -> String {
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.Data1,
        guid.Data2,
        guid.Data3,
        guid.Data4[0],
        guid.Data4[1],
        guid.Data4[2],
        guid.Data4[3],
        guid.Data4[4],
        guid.Data4[5],
        guid.Data4[6],
        guid.Data4[7],
    )
}

/// A fresh GUID from Windows' own generator (`CoCreateGuid`), in `format_guid`'s text form.
pub fn new_guid() -> String {
    let mut guid: winapi::shared::guiddef::GUID = unsafe { std::mem::zeroed() };
    unsafe {
        winapi::um::combaseapi::CoCreateGuid(&mut guid);
    }
    format_guid(&guid)
}

/// Creates an album for `collection_id` with every other setting at its default (A4, with its
/// own copy of that paper, portrait, 10 mm safe margin, no page limit, double-sided, one page)
/// and a new GUID — backs the collection context menu's Create Album. Returns the new album's id.
pub fn create_album(conn: &Connection, collection_id: i64, name: &str) -> Result<i64, DbError> {
    let paper = crate::paper_defaults::default_paper();
    conn.execute(
        "INSERT INTO album_settings (guid, collection_id, name, created_at, paper_size, paper_name, paper_width_mm, paper_height_mm) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![new_guid(), collection_id, name, chrono::Utc::now(), paper.key, paper.name, paper.width_mm, paper.height_mm],
    )
    .map_err(DbError::Sqlite)?;
    Ok(conn.last_insert_rowid())
}

/// A single album by id.
pub fn get_album(conn: &Connection, id: i64) -> Result<Option<AlbumRecord>, DbError> {
    conn.query_row(&format!("SELECT {ALBUM_COLUMNS} FROM album_settings WHERE id = ?1"), rusqlite::params![id], map_album_row)
        .optional()
        .map_err(DbError::Sqlite)
}

/// Every album, ordered by id ascending — backs the Library tree's Albums node.
pub fn list_albums(conn: &Connection) -> Result<Vec<AlbumRecord>, DbError> {
    let mut stmt = conn.prepare(&format!("SELECT {ALBUM_COLUMNS} FROM album_settings ORDER BY id ASC")).map_err(DbError::Sqlite)?;
    let rows = stmt.query_map([], map_album_row).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Every album made from `collection_id`, ordered by id ascending.
pub fn list_albums_for_collection(conn: &Connection, collection_id: i64) -> Result<Vec<AlbumRecord>, DbError> {
    let mut stmt = conn
        .prepare(&format!("SELECT {ALBUM_COLUMNS} FROM album_settings WHERE collection_id = ?1 ORDER BY id ASC"))
        .map_err(DbError::Sqlite)?;
    let rows = stmt.query_map(rusqlite::params![collection_id], map_album_row).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Saves every editable setting of `album` (everything but its id, GUID and collection) —
/// backs the Album window's Properties pane and its page-flip controls.
pub fn update_album(conn: &Connection, album: &AlbumRecord) -> Result<(), DbError> {
    conn.execute(
        "UPDATE album_settings SET name = ?2, paper_size = ?3, orientation = ?4, margin_mm = ?5, page_count = ?6, \
         page_limit = ?7, double_sided = ?8, current_page = ?9, settings_locked = ?10, \
         default_border_width_mm = ?11, default_corner_radius_mm = ?12, paper_name = ?13, \
         paper_width_mm = ?14, paper_height_mm = ?15 WHERE id = ?1",
        rusqlite::params![
            album.id,
            album.name,
            album.paper_size,
            album.orientation,
            album.margin_mm,
            album.page_count,
            album.page_limit,
            album.double_sided,
            album.current_page,
            album.settings_locked,
            album.default_border_width_mm,
            album.default_corner_radius_mm,
            album.paper.as_ref().map(|p| p.name.clone()),
            album.paper.as_ref().map(|p| p.width_mm),
            album.paper.as_ref().map(|p| p.height_mm),
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// The tables holding what sits on an album's pages, each keyed by `album_id` and the
/// `first_page` of its page/spread.
const PAGE_TABLES: [&str; 3] = ["album_spread_designs", "album_area_photos", "album_text_areas"];

/// Remove Page: takes pages `removed` (first, last) out of the album, in one transaction —
/// deletes what sat on them (design selections, photos, text areas), moves everything on later
/// pages up by the number removed (as `album_layout::shifted_page`), and saves `album`, which is
/// the album as it is afterwards (`album_layout::with_pages_removed`). The designs themselves
/// are kept.
pub fn remove_pages(conn: &Connection, album: &AlbumRecord, removed: (i64, i64)) -> Result<(), DbError> {
    let (first, last) = removed;
    let count = last - first + 1;
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    for table in PAGE_TABLES {
        tx.execute(&format!("DELETE FROM {table} WHERE album_id = ?1 AND first_page BETWEEN ?2 AND ?3"), rusqlite::params![album.id, first, last])
            .map_err(DbError::Sqlite)?;
        // Through negative numbers, so no row ever lands on a key another still holds.
        tx.execute(
            &format!("UPDATE {table} SET first_page = -(first_page - ?3) WHERE album_id = ?1 AND first_page > ?2"),
            rusqlite::params![album.id, last, count],
        )
        .map_err(DbError::Sqlite)?;
        tx.execute(&format!("UPDATE {table} SET first_page = -first_page WHERE album_id = ?1 AND first_page < 0"), rusqlite::params![album.id])
            .map_err(DbError::Sqlite)?;
    }
    update_album(&tx, album)?;
    tx.commit().map_err(DbError::Sqlite)
}

/// The Pages overview's Apply and Insert Page: renumbers what sits on each moved page/spread
/// (design selections, photos, text areas) from its old first page to its new one — `moves`,
/// from `album_pages::page_mapping` — gives inserted pages the designs chosen for them
/// (`new_designs`: (first page, design), from `album_pages::new_designs`) and saves `album`, the
/// album as it is afterwards (its new page count and shown page), in one transaction. Nothing is
/// deleted; inserted pages have no photos or text.
pub fn rearrange_pages(conn: &Connection, album: &AlbumRecord, moves: &[(i64, i64)], new_designs: &[(i64, i64)]) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    for table in PAGE_TABLES {
        // Through negative numbers, so no row ever lands on a key another still holds.
        for (old, new) in moves {
            tx.execute(&format!("UPDATE {table} SET first_page = ?3 WHERE album_id = ?1 AND first_page = ?2"), rusqlite::params![album.id, old, -new])
                .map_err(DbError::Sqlite)?;
        }
        tx.execute(&format!("UPDATE {table} SET first_page = -first_page WHERE album_id = ?1 AND first_page < 0"), rusqlite::params![album.id])
            .map_err(DbError::Sqlite)?;
    }
    for (first_page, design) in new_designs {
        super::designs::select_design(&tx, album.id, *first_page, *design)?;
    }
    update_album(&tx, album)?;
    tx.commit().map_err(DbError::Sqlite)
}

/// Deletes one album with its designs, their photo areas and its page/spread selections, in
/// one transaction — backs the Albums tree node's Delete context menu item.
pub fn delete_album(conn: &Connection, id: i64) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    super::designs::delete_for_albums(&tx, "id = ?1", id)?;
    tx.execute("DELETE FROM album_settings WHERE id = ?1", rusqlite::params![id]).map_err(DbError::Sqlite)?;
    tx.commit().map_err(DbError::Sqlite)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrated_conn_with_collection() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::apply(&mut conn).unwrap();
        let id = crate::db::collections::create_collection(&conn, "Trip", "", "t").unwrap();
        (conn, id)
    }

    #[test]
    fn format_guid_uses_the_standard_hyphenated_form() {
        let guid = winapi::shared::guiddef::GUID {
            Data1: 0x6b29fc40,
            Data2: 0xca47,
            Data3: 0x1067,
            Data4: [0xb3, 0x1d, 0x00, 0xdd, 0x01, 0x06, 0x62, 0xda],
        };
        assert_eq!(format_guid(&guid), "6b29fc40-ca47-1067-b31d-00dd010662da");
    }

    #[test]
    fn new_guid_is_well_formed_and_unique() {
        let a = new_guid();
        let b = new_guid();
        assert_ne!(a, b);
        let groups: Vec<usize> = a.split('-').map(str::len).collect();
        assert_eq!(groups, vec![8, 4, 4, 4, 12]);
        assert!(a.chars().all(|c| c == '-' || c.is_ascii_hexdigit()));
    }

    #[test]
    fn a_new_album_has_the_default_settings() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "Trip Album").unwrap();

        let album = get_album(&conn, id).unwrap().unwrap();

        assert_eq!(album.collection_id, collection_id);
        assert_eq!(album.name, "Trip Album");
        assert_eq!(album.paper_size, "A4");
        assert_eq!(album.orientation, "portrait");
        assert_eq!(album.margin_mm, 10.0);
        assert_eq!(album.page_count, 1);
        assert_eq!(album.page_limit, None);
        assert!(album.double_sided);
        assert_eq!(album.current_page, 1);
        assert!(!album.settings_locked, "a new album starts unlocked");
        assert_eq!((album.default_border_width_mm, album.default_corner_radius_mm), (0.0, 0.0), "no border, square corners");
        assert_eq!(album.guid.len(), 36);
    }

    #[test]
    fn an_album_keeps_its_own_copy_of_its_paper() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let mut album = get_album(&conn, id).unwrap().unwrap();
        assert_eq!(album.paper, Some(crate::paper_defaults::default_paper()), "a new album is on its own copy of A4");

        let paper = PaperSize { key: "custom:abc".into(), name: "Photo book".into(), width_mm: 200.0, height_mm: 250.0 };
        album.paper_size = paper.key.clone();
        album.paper = Some(paper.clone());
        update_album(&conn, &album).unwrap();
        assert_eq!(get_album(&conn, id).unwrap().unwrap().paper, Some(paper));
    }

    #[test]
    fn an_older_album_gets_a_copy_of_its_standard_paper() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let letter = create_album(&conn, collection_id, "Letter").unwrap();
        let lost = create_album(&conn, collection_id, "Lost").unwrap();
        conn.execute("UPDATE album_settings SET paper_size = 'LETTER', paper_name = NULL WHERE id = ?1", [letter]).unwrap();
        conn.execute("UPDATE album_settings SET paper_size = 'custom:gone', paper_name = NULL WHERE id = ?1", [lost]).unwrap();
        assert_eq!(get_album(&conn, letter).unwrap().unwrap().paper, None);

        fill_in_paper_copies(&conn).unwrap();

        assert_eq!(get_album(&conn, letter).unwrap().unwrap().paper, crate::paper_defaults::default_for_key("LETTER"));
        let lost = get_album(&conn, lost).unwrap().unwrap();
        assert_eq!((lost.paper_size.as_str(), lost.paper), ("A4", Some(crate::paper_defaults::default_paper())));
    }

    #[test]
    fn every_album_gets_its_own_guid() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let a = create_album(&conn, collection_id, "A").unwrap();
        let b = create_album(&conn, collection_id, "B").unwrap();
        assert_ne!(get_album(&conn, a).unwrap().unwrap().guid, get_album(&conn, b).unwrap().unwrap().guid);
    }

    #[test]
    fn update_album_round_trips_every_editable_setting() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let mut album = get_album(&conn, id).unwrap().unwrap();
        album.name = "Renamed".to_string();
        album.paper_size = "LETTER".to_string();
        album.paper = crate::paper_defaults::default_for_key("LETTER");
        album.orientation = "landscape".to_string();
        album.margin_mm = 12.5;
        album.page_count = 8;
        album.page_limit = Some(8);
        album.double_sided = false;
        album.current_page = 5;
        album.settings_locked = true;
        album.default_border_width_mm = 1.5;
        album.default_corner_radius_mm = 4.0;

        update_album(&conn, &album).unwrap();

        assert_eq!(get_album(&conn, id).unwrap().unwrap(), album);
    }

    #[test]
    fn removing_a_spread_drops_its_content_and_moves_later_pages_up() {
        use crate::db::{designs, text_areas};
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let album = AlbumRecord { page_count: 7, current_page: 4, ..get_album(&conn, id).unwrap().unwrap() };
        update_album(&conn, &album).unwrap();
        let design = designs::create_design(&conn, id, "spread").unwrap();
        let area = designs::create_area(
            &conn,
            &crate::db::models::DesignAreaRecord {
                id: 0,
                guid: String::new(),
                design_id: design,
                center_x_mm: 50.0,
                center_y_mm: 60.0,
                width_mm: 40.0,
                height_mm: 30.0,
                rotation_deg: 0.0,
                layer: 1,
                letter_order: 0,
                corner_radius_mm: 0.0,
                border_width_mm: 0.0,
                border_color: 0,
            },
        )
        .unwrap();
        // Something on every spread: 1, 2–3, 4–5 (removed), 6–7.
        for page in [1, 2, 4, 6] {
            designs::select_design(&conn, id, page, design).unwrap();
            designs::place_photo(&conn, id, page, area, &format!("k{page}")).unwrap();
            let g = crate::album_designs::Geom { center: (50.0, 50.0), size: (40.0, 10.0), rotation_deg: 0.0 };
            let text = crate::db::models::TextAreaRecord { text: format!("p{page}"), ..crate::album_text::new_text_area(id, page, g, &[]) };
            text_areas::create_text_area(&conn, &text).unwrap();
        }

        let after = crate::album_layout::with_pages_removed(&album, (4, 5));
        remove_pages(&conn, &after, (4, 5)).unwrap();

        let mut pages: Vec<i64> = designs::spread_designs(&conn, id).unwrap().into_iter().map(|(p, _)| p).collect();
        pages.sort();
        assert_eq!(pages, vec![1, 2, 4]);
        let mut photos: Vec<(i64, String)> = designs::area_photos(&conn, id).unwrap().into_iter().map(|p| (p.first_page, p.image_key)).collect();
        photos.sort();
        assert_eq!(photos, vec![(1, "k1".to_string()), (2, "k2".to_string()), (4, "k6".to_string())]);
        let mut texts: Vec<(i64, String)> = text_areas::list_text_areas(&conn, id).unwrap().into_iter().map(|t| (t.first_page, t.text)).collect();
        texts.sort();
        assert_eq!(texts, vec![(1, "p1".to_string()), (2, "p2".to_string()), (4, "p6".to_string())]);
        let saved = get_album(&conn, id).unwrap().unwrap();
        assert_eq!((saved.page_count, saved.current_page), (5, 4));
    }

    #[test]
    fn rearranging_moves_each_spreads_content_with_it() {
        use crate::album_pages;
        use crate::db::{designs, text_areas};
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let album = AlbumRecord { page_count: 5, current_page: 4, ..get_album(&conn, id).unwrap().unwrap() };
        update_album(&conn, &album).unwrap();
        let design = designs::create_design(&conn, id, "spread").unwrap();
        let area = designs::create_area(
            &conn,
            &crate::db::models::DesignAreaRecord {
                id: 0,
                guid: String::new(),
                design_id: design,
                center_x_mm: 50.0,
                center_y_mm: 60.0,
                width_mm: 40.0,
                height_mm: 30.0,
                rotation_deg: 0.0,
                layer: 1,
                letter_order: 0,
                corner_radius_mm: 0.0,
                border_width_mm: 0.0,
                border_color: 0,
            },
        )
        .unwrap();
        // Cover, 2–3, 4–5, each with a design, a photo and a text.
        for page in [1, 2, 4] {
            designs::select_design(&conn, id, page, design).unwrap();
            designs::place_photo(&conn, id, page, area, &format!("k{page}")).unwrap();
            let g = crate::album_designs::Geom { center: (50.0, 50.0), size: (40.0, 10.0), rotation_deg: 0.0 };
            let text = crate::db::models::TextAreaRecord { text: format!("p{page}"), ..crate::album_text::new_text_area(id, page, g, &[]) };
            text_areas::create_text_area(&conn, &text).unwrap();
        }
        // Swap the two spreads and put a blank spread between them: cover, 4–5, new, 2–3.
        let order = album_pages::current_order(&album);
        let (order, _) = album_pages::move_units(&order, &[2], 1).unwrap();
        let order = album_pages::insert_at(&album, &order, 2, Some(design)).unwrap();
        let mapping = album_pages::page_mapping(&album, &order);
        let after = album_pages::album_after(&album, &mapping, None);

        rearrange_pages(&conn, &after, &mapping.moves, &album_pages::new_designs(&album, &order)).unwrap();

        let mut pages: Vec<i64> = designs::spread_designs(&conn, id).unwrap().into_iter().map(|(p, _)| p).collect();
        pages.sort();
        assert_eq!(pages, vec![1, 2, 4, 6], "the new spread 4–5 uses the design chosen for it");
        let mut photos: Vec<(i64, String)> = designs::area_photos(&conn, id).unwrap().into_iter().map(|p| (p.first_page, p.image_key)).collect();
        photos.sort();
        assert_eq!(photos, vec![(1, "k1".to_string()), (2, "k4".to_string()), (6, "k2".to_string())]);
        let mut texts: Vec<(i64, String)> = text_areas::list_text_areas(&conn, id).unwrap().into_iter().map(|t| (t.first_page, t.text)).collect();
        texts.sort();
        assert_eq!(texts, vec![(1, "p1".to_string()), (2, "p4".to_string()), (6, "p2".to_string())]);
        let saved = get_album(&conn, id).unwrap().unwrap();
        assert_eq!((saved.page_count, saved.current_page), (7, 2), "still showing the spread that was 4–5");
    }

    #[test]
    fn removing_a_page_moves_neighbouring_keys_up_without_colliding() {
        use crate::db::designs;
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let album = AlbumRecord { page_count: 5, double_sided: false, current_page: 2, ..get_album(&conn, id).unwrap().unwrap() };
        update_album(&conn, &album).unwrap();
        let design = designs::create_design(&conn, id, "page").unwrap();
        for page in 1..=5 {
            designs::select_design(&conn, id, page, design).unwrap();
        }

        remove_pages(&conn, &crate::album_layout::with_pages_removed(&album, (2, 2)), (2, 2)).unwrap();

        let mut pages: Vec<i64> = designs::spread_designs(&conn, id).unwrap().into_iter().map(|(p, _)| p).collect();
        pages.sort();
        assert_eq!(pages, vec![1, 2, 3, 4]);
        assert_eq!(get_album(&conn, id).unwrap().unwrap().page_count, 4);
    }

    #[test]
    fn update_album_never_changes_the_guid() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let id = create_album(&conn, collection_id, "A").unwrap();
        let original = get_album(&conn, id).unwrap().unwrap();
        let tampered = AlbumRecord { guid: "x".to_string(), ..original.clone() };

        update_album(&conn, &tampered).unwrap();

        assert_eq!(get_album(&conn, id).unwrap().unwrap().guid, original.guid);
    }

    #[test]
    fn a_collection_can_have_many_albums_listed_by_collection() {
        let (conn, trip) = migrated_conn_with_collection();
        let other = crate::db::collections::create_collection(&conn, "Other", "", "o").unwrap();
        create_album(&conn, trip, "A4 version").unwrap();
        create_album(&conn, trip, "Letter version").unwrap();
        create_album(&conn, other, "Other album").unwrap();

        let names: Vec<String> = list_albums_for_collection(&conn, trip).unwrap().into_iter().map(|a| a.name).collect();

        assert_eq!(names, vec!["A4 version", "Letter version"]);
        assert_eq!(list_albums(&conn).unwrap().len(), 3);
    }

    #[test]
    fn delete_album_removes_only_that_album() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let a = create_album(&conn, collection_id, "A").unwrap();
        let b = create_album(&conn, collection_id, "B").unwrap();

        delete_album(&conn, a).unwrap();

        assert_eq!(get_album(&conn, a).unwrap(), None);
        assert!(get_album(&conn, b).unwrap().is_some());
    }

    #[test]
    fn the_guid_column_is_unique() {
        let (conn, collection_id) = migrated_conn_with_collection();
        let insert = |guid: &str| {
            conn.execute(
                "INSERT INTO album_settings (guid, collection_id, name, created_at) VALUES (?1, ?2, 'A', '2026-01-01')",
                rusqlite::params![guid, collection_id],
            )
        };
        insert("same").unwrap();
        assert!(insert("same").is_err());
    }
}
