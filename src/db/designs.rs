//! An album's designs (`album_designs`), their photo areas (`album_design_areas`) and which
//! design each page/spread selects (`album_spread_designs`). A design belongs to one album and
//! is either a one-page or a two-page spread layout; any number of the album's pages/spreads
//! may select the same design. Designs and areas carry a GUID, like albums, for later features.
//! The photos placed in the areas (`album_area_photos`) belong to an area *on one page/spread*,
//! since a design is shared by many.

use rusqlite::Connection;

use super::albums::new_guid;
use crate::album_designs;
use super::models::{AlbumRecord, AreaPhotoRecord, DesignAreaRecord, DesignRecord};
use super::DbError;

const AREA_COLUMNS: &str =
    "id, guid, design_id, center_x_mm, center_y_mm, width_mm, height_mm, rotation_deg, layer, letter_order, corner_radius_mm, border_width_mm, border_color";

fn map_area_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DesignAreaRecord> {
    Ok(DesignAreaRecord {
        id: row.get(0)?,
        guid: row.get(1)?,
        design_id: row.get(2)?,
        center_x_mm: row.get(3)?,
        center_y_mm: row.get(4)?,
        width_mm: row.get(5)?,
        height_mm: row.get(6)?,
        rotation_deg: row.get(7)?,
        layer: row.get(8)?,
        letter_order: row.get(9)?,
        corner_radius_mm: row.get(10)?,
        border_width_mm: row.get(11)?,
        border_color: row.get(12)?,
    })
}

fn insert_design(conn: &Connection, album_id: i64, kind: &str, name: &str, is_default: bool) -> Result<i64, DbError> {
    conn.execute(
        "INSERT INTO album_designs (guid, album_id, kind, created_at, name, is_default) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![new_guid(), album_id, kind, chrono::Utc::now(), name, is_default],
    )
    .map_err(DbError::Sqlite)?;
    Ok(conn.last_insert_rowid())
}

/// Creates an empty design of `kind` (`"page"` or `"spread"`) in `album_id`, named the next
/// "Design N" (`album_designs::next_design_name`). Returns its id.
pub fn create_design(conn: &Connection, album_id: i64, kind: &str) -> Result<i64, DbError> {
    let name = album_designs::next_design_name(&list_designs(conn, album_id)?);
    insert_design(conn, album_id, kind, &name, false)
}

/// Every design of `album_id` — the Album window's Designs strip: the defaults first (Default
/// Page, then Default Spread), then the others in the order they were made.
pub fn list_designs(conn: &Connection, album_id: i64) -> Result<Vec<DesignRecord>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT id, guid, album_id, kind, name, is_default FROM album_designs WHERE album_id = ?1              ORDER BY is_default DESC, id ASC",
        )
        .map_err(DbError::Sqlite)?;
    let rows = stmt
        .query_map(rusqlite::params![album_id], |row| {
            Ok(DesignRecord {
                id: row.get(0)?,
                guid: row.get(1)?,
                album_id: row.get(2)?,
                kind: row.get(3)?,
                name: row.get(4)?,
                is_default: row.get(5)?,
            })
        })
        .map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Adds a design called `name` of `kind` to `album_id` with the given photo areas (their `id`,
/// `guid` and `design_id` are replaced: each gets a new row and GUID in the new design), in one
/// transaction — a design copied in from the design library. Returns the new design's id.
pub fn create_design_with_areas(conn: &Connection, album_id: i64, kind: &str, name: &str, areas: &[DesignAreaRecord]) -> Result<i64, DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    let id = insert_design(&tx, album_id, kind, name, false)?;
    for area in areas {
        create_area(&tx, &DesignAreaRecord { design_id: id, ..area.clone() })?;
    }
    tx.commit().map_err(DbError::Sqlite)?;
    Ok(id)
}

/// Renames a design (the caller has already trimmed `name`; `album_designs::parse_design_name`).
pub fn rename_design(conn: &Connection, design_id: i64, name: &str) -> Result<(), DbError> {
    conn.execute("UPDATE album_designs SET name = ?2 WHERE id = ?1", rusqlite::params![design_id, name]).map_err(DbError::Sqlite)?;
    Ok(())
}

/// Gives `album` the default designs it needs (`album_designs::default_kinds`: Default Page,
/// and Default Spread when double-sided) and every page/spread without a design of its kind
/// its default, in one transaction. Idempotent: run on album creation, on opening the project
/// (bringing older albums up to date), after a settings change and after Delete Design.
pub fn ensure_defaults(conn: &Connection, album: &AlbumRecord) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    let mut designs = list_designs(&tx, album.id)?;
    for kind in album_designs::default_kinds(album.double_sided) {
        if album_designs::default_for(kind, &designs).is_none() {
            insert_design(&tx, album.id, kind.key(), album_designs::default_name(kind), true)?;
            designs = list_designs(&tx, album.id)?;
        }
    }
    let selections = spread_designs(&tx, album.id)?;
    for (page, kind) in album_designs::pages_missing_design(album.page_count, album.double_sided, &selections, &designs) {
        if let Some(default) = album_designs::default_for(kind, &designs) {
            select_design(&tx, album.id, page, default.id)?;
        }
    }
    tx.commit().map_err(DbError::Sqlite)
}

/// Deletes a design, its areas (and the photos placed in them) and every page/spread selection
/// of it, in one transaction. A default design can't be deleted (`DbError::Refused`).
pub fn delete_design(conn: &Connection, design_id: i64) -> Result<(), DbError> {
    use rusqlite::OptionalExtension;
    let is_default: Option<bool> = conn
        .query_row("SELECT is_default FROM album_designs WHERE id = ?1", rusqlite::params![design_id], |row| row.get(0))
        .optional()
        .map_err(DbError::Sqlite)?;
    if is_default == Some(true) {
        return Err(DbError::Refused("A default design can't be deleted."));
    }
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    tx.execute(
        "DELETE FROM album_area_photos WHERE area_id IN (SELECT id FROM album_design_areas WHERE design_id = ?1)",
        rusqlite::params![design_id],
    )
    .map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM album_spread_designs WHERE design_id = ?1", rusqlite::params![design_id]).map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM album_design_areas WHERE design_id = ?1", rusqlite::params![design_id]).map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM album_designs WHERE id = ?1", rusqlite::params![design_id]).map_err(DbError::Sqlite)?;
    tx.commit().map_err(DbError::Sqlite)
}

/// Deletes every design, area and selection of the albums matched by `album_filter` (an SQL
/// condition on `album_settings`, bound to `param`) — the cascade run by deleting an album or a
/// collection, inside the caller's transaction.
pub(crate) fn delete_for_albums(conn: &Connection, album_filter: &str, param: i64) -> Result<(), DbError> {
    let albums = format!("SELECT id FROM album_settings WHERE {album_filter}");
    let designs = format!("SELECT id FROM album_designs WHERE album_id IN ({albums})");
    for sql in [
        format!("DELETE FROM album_area_photos WHERE album_id IN ({albums})"),
        format!("DELETE FROM album_text_areas WHERE album_id IN ({albums})"),
        format!("DELETE FROM album_spread_designs WHERE album_id IN ({albums})"),
        format!("DELETE FROM album_design_areas WHERE design_id IN ({designs})"),
        format!("DELETE FROM album_designs WHERE album_id IN ({albums})"),
    ] {
        conn.execute(&sql, rusqlite::params![param]).map_err(DbError::Sqlite)?;
    }
    Ok(())
}

/// Every photo area of `design_id`, ordered by id ascending.
pub fn list_design_areas(conn: &Connection, design_id: i64) -> Result<Vec<DesignAreaRecord>, DbError> {
    let mut stmt = conn
        .prepare(&format!("SELECT {AREA_COLUMNS} FROM album_design_areas WHERE design_id = ?1 ORDER BY id ASC"))
        .map_err(DbError::Sqlite)?;
    let rows = stmt.query_map(rusqlite::params![design_id], map_area_row).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Every photo area of every design of `album_id` — rescaled together on a paper change.
pub fn list_album_areas(conn: &Connection, album_id: i64) -> Result<Vec<DesignAreaRecord>, DbError> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {AREA_COLUMNS} FROM album_design_areas \
             WHERE design_id IN (SELECT id FROM album_designs WHERE album_id = ?1) ORDER BY id ASC"
        ))
        .map_err(DbError::Sqlite)?;
    let rows = stmt.query_map(rusqlite::params![album_id], map_area_row).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// A single photo area by id (tests read back what was saved).
#[cfg(test)]
pub fn get_area(conn: &Connection, id: i64) -> Result<Option<DesignAreaRecord>, DbError> {
    use rusqlite::OptionalExtension;
    conn.query_row(&format!("SELECT {AREA_COLUMNS} FROM album_design_areas WHERE id = ?1"), rusqlite::params![id], map_area_row)
        .optional()
        .map_err(DbError::Sqlite)
}

/// Inserts `area` (its `id` and `guid` are ignored: a new id and GUID are assigned) into its
/// design. Returns the new id.
pub fn create_area(conn: &Connection, area: &DesignAreaRecord) -> Result<i64, DbError> {
    conn.execute(
        "INSERT INTO album_design_areas (guid, design_id, center_x_mm, center_y_mm, width_mm, height_mm, \
         rotation_deg, layer, letter_order, created_at, corner_radius_mm, \
         border_width_mm, border_color) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
        rusqlite::params![
            new_guid(),
            area.design_id,
            area.center_x_mm,
            area.center_y_mm,
            area.width_mm,
            area.height_mm,
            area.rotation_deg,
            area.layer,
            area.letter_order,
            chrono::Utc::now(),
            area.corner_radius_mm,
            area.border_width_mm,
            area.border_color
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(conn.last_insert_rowid())
}

fn write_area(conn: &Connection, area: &DesignAreaRecord) -> Result<(), DbError> {
    conn.execute(
        "UPDATE album_design_areas SET center_x_mm = ?2, center_y_mm = ?3, width_mm = ?4, height_mm = ?5, \
         rotation_deg = ?6, layer = ?7, letter_order = ?8, corner_radius_mm = ?9, \
         border_width_mm = ?10, border_color = ?11 WHERE id = ?1",
        rusqlite::params![
            area.id,
            area.center_x_mm,
            area.center_y_mm,
            area.width_mm,
            area.height_mm,
            area.rotation_deg,
            area.layer,
            area.letter_order,
            area.corner_radius_mm,
            area.border_width_mm,
            area.border_color
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Saves an area's geometry, layer and letter order (never its GUID or design).
pub fn update_area(conn: &Connection, area: &DesignAreaRecord) -> Result<(), DbError> {
    write_area(conn, area)
}

/// Saves several areas in one transaction — letter swaps, renumbering and rescaling.
pub fn update_areas(conn: &Connection, areas: &[DesignAreaRecord]) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    for area in areas {
        write_area(&tx, area)?;
    }
    tx.commit().map_err(DbError::Sqlite)
}

/// Deletes one photo area and the photos placed in it.
pub fn delete_area(conn: &Connection, id: i64) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM album_area_photos WHERE area_id = ?1", rusqlite::params![id]).map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM album_design_areas WHERE id = ?1", rusqlite::params![id]).map_err(DbError::Sqlite)?;
    tx.commit().map_err(DbError::Sqlite)
}

/// Every page/spread selection of `album_id` as `(first_page, design_id)`, by page.
pub fn spread_designs(conn: &Connection, album_id: i64) -> Result<Vec<(i64, i64)>, DbError> {
    let mut stmt = conn
        .prepare("SELECT first_page, design_id FROM album_spread_designs WHERE album_id = ?1 ORDER BY first_page ASC")
        .map_err(DbError::Sqlite)?;
    let rows = stmt.query_map(rusqlite::params![album_id], |row| Ok((row.get(0)?, row.get(1)?))).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Makes the page/spread starting at `first_page` use `design_id`, replacing any earlier
/// selection — a page/spread selects exactly one design.
pub fn select_design(conn: &Connection, album_id: i64, first_page: i64, design_id: i64) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO album_spread_designs (album_id, first_page, design_id) VALUES (?1, ?2, ?3) \
         ON CONFLICT(album_id, first_page) DO UPDATE SET design_id = excluded.design_id",
        rusqlite::params![album_id, first_page, design_id],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Removes the selections of the pages/spreads starting at each of `first_pages` (the designs
/// themselves are kept) — run when a Pages or Double-sided change makes them stale.
pub fn clear_selections(conn: &Connection, album_id: i64, first_pages: &[i64]) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    for page in first_pages {
        tx.execute("DELETE FROM album_spread_designs WHERE album_id = ?1 AND first_page = ?2", rusqlite::params![album_id, page])
            .map_err(DbError::Sqlite)?;
    }
    tx.commit().map_err(DbError::Sqlite)
}

/// Places the photo `image_key` in area `area_id` on the page/spread starting at `first_page`,
/// replacing any photo already there (a new photo starts uncropped: centred, just covering the
/// area): an area holds one photo per page/spread.
pub fn place_photo(conn: &Connection, album_id: i64, first_page: i64, area_id: i64, image_key: &str) -> Result<(), DbError> {
    conn.execute(
        "INSERT INTO album_area_photos (album_id, first_page, area_id, image_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT(album_id, first_page, area_id) DO UPDATE SET image_key = excluded.image_key, created_at = excluded.created_at, \
         crop_zoom = 1, crop_x = 0.5, crop_y = 0.5",
        rusqlite::params![album_id, first_page, area_id, image_key, chrono::Utc::now()],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Takes the photo out of area `area_id` on the page/spread starting at `first_page`.
pub fn remove_photo(conn: &Connection, album_id: i64, first_page: i64, area_id: i64) -> Result<(), DbError> {
    conn.execute(
        "DELETE FROM album_area_photos WHERE album_id = ?1 AND first_page = ?2 AND area_id = ?3",
        rusqlite::params![album_id, first_page, area_id],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Saves which part of the photo in area `area_id` on the page/spread starting at `first_page`
/// shows (see `AreaPhotoRecord`).
pub fn set_photo_crop(conn: &Connection, album_id: i64, first_page: i64, area_id: i64, zoom: f64, x: f64, y: f64) -> Result<(), DbError> {
    conn.execute(
        "UPDATE album_area_photos SET crop_zoom = ?4, crop_x = ?5, crop_y = ?6 WHERE album_id = ?1 AND first_page = ?2 AND area_id = ?3",
        rusqlite::params![album_id, first_page, area_id, zoom, x, y],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Every photo placed in `album_id`, by page then area.
pub fn area_photos(conn: &Connection, album_id: i64) -> Result<Vec<AreaPhotoRecord>, DbError> {
    let mut stmt = conn
        .prepare(
            "SELECT first_page, area_id, image_key, crop_zoom, crop_x, crop_y FROM album_area_photos WHERE album_id = ?1 \
             ORDER BY first_page, area_id",
        )
        .map_err(DbError::Sqlite)?;
    let rows = stmt
        .query_map(rusqlite::params![album_id], |row| {
            Ok(AreaPhotoRecord {
                first_page: row.get(0)?,
                area_id: row.get(1)?,
                image_key: row.get(2)?,
                crop_zoom: row.get(3)?,
                crop_x: row.get(4)?,
                crop_y: row.get(5)?,
            })
        })
        .map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::apply(&mut conn).unwrap();
        let collection = crate::db::collections::create_collection(&conn, "Trip", "", "t").unwrap();
        let album = crate::db::albums::create_album(&conn, collection, "Trip Album").unwrap();
        (conn, album)
    }

    fn area(design_id: i64, letter: i64) -> DesignAreaRecord {
        DesignAreaRecord {
            id: 0,
            guid: String::new(),
            design_id,
            center_x_mm: 50.0,
            center_y_mm: 60.0,
            width_mm: 40.0,
            height_mm: 30.0,
            rotation_deg: 0.0,
            layer: 1,
            letter_order: letter,
            corner_radius_mm: 0.0,
            border_width_mm: 0.0,
            border_color: 0,
        }
    }

    fn get_album(conn: &Connection, id: i64) -> AlbumRecord {
        crate::db::albums::get_album(conn, id).unwrap().unwrap()
    }

    fn set_layout(conn: &Connection, id: i64, page_count: i64, double_sided: bool) -> AlbumRecord {
        let album = AlbumRecord { page_count, double_sided, ..get_album(conn, id) };
        crate::db::albums::update_album(conn, &album).unwrap();
        album
    }

    fn defaults(conn: &Connection, album: i64) -> Vec<(String, String)> {
        list_designs(conn, album).unwrap().into_iter().filter(|d| d.is_default).map(|d| (d.kind, d.name)).collect()
    }

    #[test]
    fn a_single_sided_album_gets_only_a_default_page() {
        let (conn, id) = album();
        let album = set_layout(&conn, id, 3, false);
        ensure_defaults(&conn, &album).unwrap();
        assert_eq!(defaults(&conn, id), [("page".to_string(), "Default Page".to_string())]);
        let page = list_designs(&conn, id).unwrap()[0].id;
        assert_eq!(spread_designs(&conn, id).unwrap(), [(1, page), (2, page), (3, page)]);
    }

    #[test]
    fn a_double_sided_album_gets_a_default_page_and_spread_once() {
        let (conn, id) = album();
        let album = set_layout(&conn, id, 4, true);
        ensure_defaults(&conn, &album).unwrap();
        ensure_defaults(&conn, &album).unwrap();
        assert_eq!(defaults(&conn, id), [("page".to_string(), "Default Page".to_string()), ("spread".to_string(), "Default Spread".to_string())]);
        let designs = list_designs(&conn, id).unwrap();
        let (page, spread) = (designs[0].id, designs[1].id);
        // [1] [2 3] [4]: the front and the lone last page are pages.
        assert_eq!(spread_designs(&conn, id).unwrap(), [(1, page), (2, spread), (4, page)]);
    }

    #[test]
    fn defaults_fill_only_pages_without_a_fitting_design() {
        let (conn, id) = album();
        let album = set_layout(&conn, id, 5, true);
        let mine = create_design(&conn, id, "spread").unwrap();
        let wrong = create_design(&conn, id, "page").unwrap();
        select_design(&conn, id, 2, mine).unwrap();
        select_design(&conn, id, 4, wrong).unwrap();
        ensure_defaults(&conn, &album).unwrap();
        let designs = list_designs(&conn, id).unwrap();
        let default_spread = designs.iter().find(|d| d.is_default && d.kind == "spread").unwrap().id;
        let default_page = designs.iter().find(|d| d.is_default && d.kind == "page").unwrap().id;
        assert_eq!(spread_designs(&conn, id).unwrap(), [(1, default_page), (2, mine), (4, default_spread)]);
        // The defaults come first in the strip, then the others in the order made.
        assert_eq!(designs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["Default Page", "Default Spread", "Design 1", "Design 2"]);
    }

    #[test]
    fn a_design_can_be_created_with_copied_areas() {
        let (conn, id) = album();
        let source = create_design(&conn, id, "page").unwrap();
        let template = DesignAreaRecord {
            id: 0,
            guid: String::new(),
            design_id: 0,
            center_x_mm: 50.0,
            center_y_mm: 60.0,
            width_mm: 30.0,
            height_mm: 20.0,
            rotation_deg: 10.0,
            layer: 3,
            letter_order: 1,
            corner_radius_mm: 2.0,
            border_width_mm: 0.5,
            border_color: 0xFF0000,
        };
        create_area(&conn, &DesignAreaRecord { design_id: source, ..template.clone() }).unwrap();

        let copy = create_design_with_areas(&conn, id, "page", "From Library", &[template.clone(), template.clone()]).unwrap();

        let design = list_designs(&conn, id).unwrap().into_iter().find(|d| d.id == copy).unwrap();
        assert_eq!((design.name.as_str(), design.kind.as_str(), design.is_default), ("From Library", "page", false));
        let areas = list_design_areas(&conn, copy).unwrap();
        assert_eq!(areas.len(), 2);
        assert_ne!(areas[0].guid, areas[1].guid);
        assert!(areas.iter().all(|a| a.design_id == copy && !a.guid.is_empty()));
        assert_eq!(DesignAreaRecord { id: 0, guid: String::new(), design_id: 0, ..areas[0].clone() }, template);
    }

    #[test]
    fn a_design_can_be_renamed() {
        let (conn, id) = album();
        let d = create_design(&conn, id, "page").unwrap();
        rename_design(&conn, d, "Beach").unwrap();
        assert_eq!(list_designs(&conn, id).unwrap()[0].name, "Beach");
        // New designs are numbered past the highest "Design N".
        rename_design(&conn, d, "Design 7").unwrap();
        create_design(&conn, id, "page").unwrap();
        assert_eq!(list_designs(&conn, id).unwrap()[1].name, "Design 8");
    }

    #[test]
    fn a_default_design_cannot_be_deleted() {
        let (conn, id) = album();
        ensure_defaults(&conn, &get_album(&conn, id)).unwrap();
        let default = list_designs(&conn, id).unwrap()[0].clone();
        assert!(default.is_default);
        assert!(matches!(delete_design(&conn, default.id), Err(DbError::Refused(_))));
        assert_eq!(list_designs(&conn, id).unwrap().len(), 2);
    }

    #[test]
    fn a_deleted_designs_pages_fall_back_to_the_default() {
        let (conn, id) = album();
        let album = set_layout(&conn, id, 3, false);
        ensure_defaults(&conn, &album).unwrap();
        let mine = create_design(&conn, id, "page").unwrap();
        select_design(&conn, id, 2, mine).unwrap();
        delete_design(&conn, mine).unwrap();
        ensure_defaults(&conn, &album).unwrap();
        let page = list_designs(&conn, id).unwrap()[0].id;
        assert_eq!(spread_designs(&conn, id).unwrap(), [(1, page), (2, page), (3, page)]);
    }

    #[test]
    fn a_design_gets_a_guid_and_its_kind() {
        let (conn, album) = album();
        let a = create_design(&conn, album, "spread").unwrap();
        let b = create_design(&conn, album, "page").unwrap();

        let designs = list_designs(&conn, album).unwrap();

        assert_eq!(designs.iter().map(|d| (d.id, d.kind.as_str())).collect::<Vec<_>>(), vec![(a, "spread"), (b, "page")]);
        assert_eq!(designs[0].guid.len(), 36);
        assert_ne!(designs[0].guid, designs[1].guid);
    }

    #[test]
    fn an_area_round_trips_with_a_new_guid() {
        let (conn, album) = album();
        let design = create_design(&conn, album, "spread").unwrap();
        let id = create_area(&conn, &area(design, 0)).unwrap();

        let stored = get_area(&conn, id).unwrap().unwrap();

        assert_eq!(stored.guid.len(), 36);
        assert_eq!(DesignAreaRecord { id: 0, guid: String::new(), ..stored }, area(design, 0));
    }

    #[test]
    fn update_area_saves_geometry_but_never_the_guid() {
        let (conn, album) = album();
        let design = create_design(&conn, album, "spread").unwrap();
        let id = create_area(&conn, &area(design, 0)).unwrap();
        let original = get_area(&conn, id).unwrap().unwrap();
        let changed = DesignAreaRecord {
            guid: "x".into(),
            center_x_mm: 1.0,
            center_y_mm: 2.0,
            width_mm: 3.0,
            height_mm: 4.0,
            rotation_deg: 45.0,
            layer: 7,
            letter_order: 2,
            corner_radius_mm: 4.5,
            border_width_mm: 1.5,
            border_color: 0xC0_10_20,
            ..original.clone()
        };

        update_area(&conn, &changed).unwrap();

        assert_eq!(get_area(&conn, id).unwrap().unwrap(), DesignAreaRecord { guid: original.guid, ..changed });
    }

    #[test]
    fn update_areas_saves_a_batch() {
        let (conn, album) = album();
        let design = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(design, 0)).unwrap();
        let b = create_area(&conn, &area(design, 1)).unwrap();
        let mut areas = list_design_areas(&conn, design).unwrap();
        areas[0].letter_order = 1;
        areas[1].letter_order = 0;

        update_areas(&conn, &areas).unwrap();

        assert_eq!(get_area(&conn, a).unwrap().unwrap().letter_order, 1);
        assert_eq!(get_area(&conn, b).unwrap().unwrap().letter_order, 0);
    }

    #[test]
    fn delete_area_removes_only_that_area() {
        let (conn, album) = album();
        let design = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(design, 0)).unwrap();
        let b = create_area(&conn, &area(design, 1)).unwrap();

        delete_area(&conn, a).unwrap();

        assert_eq!(list_design_areas(&conn, design).unwrap().iter().map(|r| r.id).collect::<Vec<_>>(), vec![b]);
    }

    #[test]
    fn list_album_areas_spans_every_design_of_the_album_only() {
        let (conn, album) = album();
        let other_album = crate::db::albums::create_album(&conn, 1, "Other").unwrap();
        let d1 = create_design(&conn, album, "spread").unwrap();
        let d2 = create_design(&conn, album, "page").unwrap();
        let d3 = create_design(&conn, other_album, "page").unwrap();
        create_area(&conn, &area(d1, 0)).unwrap();
        create_area(&conn, &area(d2, 0)).unwrap();
        create_area(&conn, &area(d3, 0)).unwrap();

        assert_eq!(list_album_areas(&conn, album).unwrap().len(), 2);
    }

    #[test]
    fn a_spread_selects_exactly_one_design() {
        let (conn, album) = album();
        let a = create_design(&conn, album, "spread").unwrap();
        let b = create_design(&conn, album, "spread").unwrap();

        select_design(&conn, album, 2, a).unwrap();
        select_design(&conn, album, 4, a).unwrap();
        select_design(&conn, album, 2, b).unwrap();

        assert_eq!(spread_designs(&conn, album).unwrap(), vec![(2, b), (4, a)]);
    }

    #[test]
    fn clear_selections_keeps_the_designs() {
        let (conn, album) = album();
        let a = create_design(&conn, album, "spread").unwrap();
        select_design(&conn, album, 2, a).unwrap();
        select_design(&conn, album, 4, a).unwrap();

        clear_selections(&conn, album, &[4]).unwrap();

        assert_eq!(spread_designs(&conn, album).unwrap(), vec![(2, a)]);
        assert_eq!(list_designs(&conn, album).unwrap().len(), 1);
    }

    #[test]
    fn delete_design_removes_its_areas_and_selections() {
        let (conn, album) = album();
        let a = create_design(&conn, album, "spread").unwrap();
        let b = create_design(&conn, album, "spread").unwrap();
        create_area(&conn, &area(a, 0)).unwrap();
        create_area(&conn, &area(b, 0)).unwrap();
        select_design(&conn, album, 2, a).unwrap();
        select_design(&conn, album, 4, b).unwrap();

        delete_design(&conn, a).unwrap();

        assert_eq!(list_designs(&conn, album).unwrap().iter().map(|d| d.id).collect::<Vec<_>>(), vec![b]);
        assert!(list_design_areas(&conn, a).unwrap().is_empty());
        assert_eq!(spread_designs(&conn, album).unwrap(), vec![(4, b)]);
    }

    #[test]
    fn deleting_an_album_deletes_its_designs_areas_and_selections() {
        let (conn, album) = album();
        let other = crate::db::albums::create_album(&conn, 1, "Other").unwrap();
        let d = create_design(&conn, album, "spread").unwrap();
        let kept = create_design(&conn, other, "spread").unwrap();
        create_area(&conn, &area(d, 0)).unwrap();
        select_design(&conn, album, 2, d).unwrap();

        crate::db::albums::delete_album(&conn, album).unwrap();

        assert!(list_designs(&conn, album).unwrap().is_empty());
        assert!(list_design_areas(&conn, d).unwrap().is_empty());
        assert!(spread_designs(&conn, album).unwrap().is_empty());
        assert_eq!(list_designs(&conn, other).unwrap().iter().map(|d| d.id).collect::<Vec<_>>(), vec![kept]);
    }

    #[test]
    fn deleting_a_collection_deletes_its_albums_designs() {
        let (mut conn, album) = album();
        let d = create_design(&conn, album, "page").unwrap();
        create_area(&conn, &area(d, 0)).unwrap();
        select_design(&conn, album, 1, d).unwrap();

        crate::db::collections::delete_collection(&mut conn, 1).unwrap();

        let count = |table: &str| -> i64 { conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap() };
        assert_eq!((count("album_designs"), count("album_design_areas"), count("album_spread_designs")), (0, 0, 0));
    }

    fn photos(conn: &Connection, album: i64) -> Vec<(i64, i64, String)> {
        area_photos(conn, album).unwrap().into_iter().map(|p| (p.first_page, p.area_id, p.image_key)).collect()
    }

    #[test]
    fn an_area_holds_one_photo_per_page_or_spread() {
        let (conn, album) = album();
        let d = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(d, 0)).unwrap();

        place_photo(&conn, album, 2, a, "k1").unwrap();
        place_photo(&conn, album, 4, a, "k2").unwrap();
        place_photo(&conn, album, 2, a, "k3").unwrap();

        assert_eq!(photos(&conn, album), vec![(2, a, "k3".to_string()), (4, a, "k2".to_string())]);
    }

    #[test]
    fn a_crop_is_saved_and_a_new_photo_starts_uncropped() {
        let (conn, album) = album();
        let d = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(d, 0)).unwrap();
        place_photo(&conn, album, 2, a, "k1").unwrap();

        set_photo_crop(&conn, album, 2, a, 2.5, 0.3, 0.6).unwrap();
        let crop = |conn: &Connection| area_photos(conn, album).unwrap().iter().map(|p| (p.crop_zoom, p.crop_x, p.crop_y)).next();
        assert_eq!(crop(&conn), Some((2.5, 0.3, 0.6)));

        place_photo(&conn, album, 2, a, "k2").unwrap();
        assert_eq!(crop(&conn), Some((1.0, 0.5, 0.5)));
    }

    #[test]
    fn remove_photo_empties_just_that_area_on_that_page() {
        let (conn, album) = album();
        let d = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(d, 0)).unwrap();
        place_photo(&conn, album, 2, a, "k1").unwrap();
        place_photo(&conn, album, 4, a, "k2").unwrap();

        remove_photo(&conn, album, 2, a).unwrap();

        assert_eq!(photos(&conn, album), vec![(4, a, "k2".to_string())]);
    }

    #[test]
    fn deleting_an_area_a_design_or_an_album_removes_its_photos() {
        let (conn, album) = album();
        let d = create_design(&conn, album, "spread").unwrap();
        let e = create_design(&conn, album, "spread").unwrap();
        let a = create_area(&conn, &area(d, 0)).unwrap();
        let b = create_area(&conn, &area(d, 1)).unwrap();
        let c = create_area(&conn, &area(e, 0)).unwrap();
        for id in [a, b, c] {
            place_photo(&conn, album, 2, id, "k").unwrap();
        }

        delete_area(&conn, a).unwrap();
        assert_eq!(photos(&conn, album).iter().map(|p| p.1).collect::<Vec<_>>(), vec![b, c]);
        delete_design(&conn, d).unwrap();
        assert_eq!(photos(&conn, album).iter().map(|p| p.1).collect::<Vec<_>>(), vec![c]);
        crate::db::albums::delete_album(&conn, album).unwrap();
        assert!(photos(&conn, album).is_empty());
    }
}
