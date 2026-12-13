//! The design library (`design_library`, `design_library_areas`): album designs saved for reuse
//! in any project. Saving copies a design's photo areas in; using one copies them back out into
//! an album (`ProjectDb::create_design_with_areas`), scaled to the album's page by the caller.

use rusqlite::{Connection, OptionalExtension};

use crate::db::models::DesignAreaRecord;
use crate::db::{new_guid, DbError};

/// One library design, as the Add from Library dialog lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryDesign {
    pub id: i64,
    pub name: String,
    /// `"page"` or `"spread"` (`album_designs::DesignKind::key`).
    pub kind: String,
    /// The page (width, height) in mm the design was saved on; a spread spans two of them.
    pub page_mm: (f64, f64),
    pub area_count: i64,
}

/// Every library design, by name.
pub fn list(conn: &Connection) -> Result<Vec<LibraryDesign>, DbError> {
    let mut stmt = conn.prepare(
        "SELECT d.id, d.name, d.kind, d.page_width_mm, d.page_height_mm, \
         (SELECT COUNT(*) FROM design_library_areas a WHERE a.design_id = d.id) \
         FROM design_library d ORDER BY d.name COLLATE NOCASE, d.kind",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(LibraryDesign {
            id: row.get(0)?,
            name: row.get(1)?,
            kind: row.get(2)?,
            page_mm: (row.get(3)?, row.get(4)?),
            area_count: row.get(5)?,
        })
    })?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// The library design named `name` of `kind`, if there is one (names are unique per kind).
pub fn find(conn: &Connection, name: &str, kind: &str) -> Result<Option<i64>, DbError> {
    conn.query_row("SELECT id FROM design_library WHERE name = ?1 AND kind = ?2", [name, kind], |row| row.get(0))
        .optional()
        .map_err(DbError::Sqlite)
}

/// Saves a design and its `areas` (drawn on a `page_mm` page) as `name`, replacing the areas of
/// a library design already called `name` of the same `kind`. Returns the library design's id.
pub fn save(conn: &Connection, name: &str, kind: &str, page_mm: (f64, f64), areas: &[DesignAreaRecord]) -> Result<i64, DbError> {
    let tx = conn.unchecked_transaction()?;
    let now = chrono::Utc::now();
    let id = match find(&tx, name, kind)? {
        Some(id) => {
            tx.execute("DELETE FROM design_library_areas WHERE design_id = ?1", [id])?;
            tx.execute(
                "UPDATE design_library SET page_width_mm = ?2, page_height_mm = ?3, updated_at = ?4 WHERE id = ?1",
                rusqlite::params![id, page_mm.0, page_mm.1, now],
            )?;
            id
        }
        None => {
            tx.execute(
                "INSERT INTO design_library (guid, name, kind, page_width_mm, page_height_mm, created_at, updated_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                rusqlite::params![new_guid(), name, kind, page_mm.0, page_mm.1, now],
            )?;
            tx.last_insert_rowid()
        }
    };
    for area in areas {
        tx.execute(
            "INSERT INTO design_library_areas (design_id, center_x_mm, center_y_mm, width_mm, height_mm, rotation_deg, \
             layer, letter_order, corner_radius_mm, border_width_mm, border_color) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            rusqlite::params![
                id,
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
        )?;
    }
    tx.commit()?;
    Ok(id)
}

/// Library design `id` with its photo areas (ordered as saved; their `id`, `guid` and
/// `design_id` are blank — they become new rows when copied into an album).
pub fn get(conn: &Connection, id: i64) -> Result<Option<(LibraryDesign, Vec<DesignAreaRecord>)>, DbError> {
    let Some(design) = list(conn)?.into_iter().find(|d| d.id == id) else { return Ok(None) };
    let mut stmt = conn.prepare(
        "SELECT center_x_mm, center_y_mm, width_mm, height_mm, rotation_deg, layer, letter_order, \
         corner_radius_mm, border_width_mm, border_color FROM design_library_areas WHERE design_id = ?1 ORDER BY id",
    )?;
    let rows = stmt.query_map([id], |row| {
        Ok(DesignAreaRecord {
            id: 0,
            guid: String::new(),
            design_id: 0,
            center_x_mm: row.get(0)?,
            center_y_mm: row.get(1)?,
            width_mm: row.get(2)?,
            height_mm: row.get(3)?,
            rotation_deg: row.get(4)?,
            layer: row.get(5)?,
            letter_order: row.get(6)?,
            corner_radius_mm: row.get(7)?,
            border_width_mm: row.get(8)?,
            border_color: row.get(9)?,
        })
    })?;
    let areas = rows.collect::<Result<Vec<_>, _>>()?;
    Ok(Some((design, areas)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibraryDb;

    fn area(x: f64, letter: i64) -> DesignAreaRecord {
        DesignAreaRecord {
            id: 99,
            guid: "album-guid".into(),
            design_id: 7,
            center_x_mm: x,
            center_y_mm: 50.0,
            width_mm: 40.0,
            height_mm: 30.0,
            rotation_deg: 15.0,
            layer: 2,
            letter_order: letter,
            corner_radius_mm: 3.0,
            border_width_mm: 1.5,
            border_color: 0x112233,
        }
    }

    #[test]
    fn a_saved_design_comes_back_with_its_areas() {
        let db = LibraryDb::open_in_memory().unwrap();
        let id = save(&db.conn, "Two up", "page", (210.0, 297.0), &[area(50.0, 0), area(150.0, 1)]).unwrap();

        let (design, areas) = get(&db.conn, id).unwrap().unwrap();

        assert_eq!(design, LibraryDesign { id, name: "Two up".into(), kind: "page".into(), page_mm: (210.0, 297.0), area_count: 2 });
        assert_eq!(areas.len(), 2);
        let expected = DesignAreaRecord { id: 0, guid: String::new(), design_id: 0, ..area(150.0, 1) };
        assert_eq!(areas[1], expected);
    }

    #[test]
    fn saving_the_same_name_and_kind_replaces_the_design() {
        let db = LibraryDb::open_in_memory().unwrap();
        let first = save(&db.conn, "Grid", "page", (210.0, 297.0), &[area(50.0, 0), area(150.0, 1)]).unwrap();
        let second = save(&db.conn, "Grid", "page", (215.9, 279.4), &[area(80.0, 0)]).unwrap();

        assert_eq!(first, second);
        let (design, areas) = get(&db.conn, first).unwrap().unwrap();
        assert_eq!(design.page_mm, (215.9, 279.4));
        assert_eq!(areas.len(), 1);
        assert_eq!(list(&db.conn).unwrap().len(), 1);
    }

    #[test]
    fn a_page_and_a_spread_may_share_a_name() {
        let db = LibraryDb::open_in_memory().unwrap();
        save(&db.conn, "Holiday", "page", (210.0, 297.0), &[]).unwrap();
        save(&db.conn, "Holiday", "spread", (210.0, 297.0), &[]).unwrap();
        assert_eq!(list(&db.conn).unwrap().len(), 2);
        assert!(find(&db.conn, "Holiday", "spread").unwrap().is_some());
        assert!(find(&db.conn, "Other", "page").unwrap().is_none());
    }
}
