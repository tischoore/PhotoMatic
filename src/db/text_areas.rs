//! Album mode's text areas (`album_text_areas`): free text placed on one page/spread of an
//! album, not part of any design. Each carries its geometry (in the page/spread's design
//! coordinates, like a photo area), its text and its formatting, which applies to the whole text.

use rusqlite::Connection;

use super::albums::new_guid;
use super::models::TextAreaRecord;
use super::DbError;

const TEXT_COLUMNS: &str = "id, guid, album_id, first_page, center_x_mm, center_y_mm, width_mm, height_mm, rotation_deg, \
     layer, text, font_face, font_size_pt, bold, italic, underline, color, align, background_color, background_alpha, margin_mm";

fn map_text_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TextAreaRecord> {
    Ok(TextAreaRecord {
        id: row.get(0)?,
        guid: row.get(1)?,
        album_id: row.get(2)?,
        first_page: row.get(3)?,
        center_x_mm: row.get(4)?,
        center_y_mm: row.get(5)?,
        width_mm: row.get(6)?,
        height_mm: row.get(7)?,
        rotation_deg: row.get(8)?,
        layer: row.get(9)?,
        text: row.get(10)?,
        font_face: row.get(11)?,
        font_size_pt: row.get(12)?,
        bold: row.get(13)?,
        italic: row.get(14)?,
        underline: row.get(15)?,
        color: row.get(16)?,
        align: row.get(17)?,
        background_color: row.get(18)?,
        background_alpha: row.get(19)?,
        margin_mm: row.get(20)?,
    })
}

/// Inserts `area` (its `id` and `guid` are ignored: a new id and GUID are assigned). Returns
/// the new id.
pub fn create_text_area(conn: &Connection, area: &TextAreaRecord) -> Result<i64, DbError> {
    conn.execute(
        "INSERT INTO album_text_areas (guid, album_id, first_page, center_x_mm, center_y_mm, width_mm, height_mm, \
         rotation_deg, layer, text, font_face, font_size_pt, bold, italic, underline, color, align, \
         background_color, background_alpha, margin_mm, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)",
        rusqlite::params![
            new_guid(),
            area.album_id,
            area.first_page,
            area.center_x_mm,
            area.center_y_mm,
            area.width_mm,
            area.height_mm,
            area.rotation_deg,
            area.layer,
            area.text,
            area.font_face,
            area.font_size_pt,
            area.bold,
            area.italic,
            area.underline,
            area.color,
            area.align,
            area.background_color,
            area.background_alpha,
            area.margin_mm,
            chrono::Utc::now(),
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(conn.last_insert_rowid())
}

/// Every text area of `album_id`, on every page/spread, ordered by id ascending.
pub fn list_text_areas(conn: &Connection, album_id: i64) -> Result<Vec<TextAreaRecord>, DbError> {
    let mut stmt = conn
        .prepare(&format!("SELECT {TEXT_COLUMNS} FROM album_text_areas WHERE album_id = ?1 ORDER BY id ASC"))
        .map_err(DbError::Sqlite)?;
    let rows = stmt.query_map(rusqlite::params![album_id], map_text_row).map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

fn write_text_area(conn: &Connection, area: &TextAreaRecord) -> Result<(), DbError> {
    conn.execute(
        "UPDATE album_text_areas SET first_page = ?2, center_x_mm = ?3, center_y_mm = ?4, width_mm = ?5, height_mm = ?6, \
         rotation_deg = ?7, layer = ?8, text = ?9, font_face = ?10, font_size_pt = ?11, bold = ?12, italic = ?13, \
         underline = ?14, color = ?15, align = ?16, \
         background_color = ?17, background_alpha = ?18, margin_mm = ?19 WHERE id = ?1",
        rusqlite::params![
            area.id,
            area.first_page,
            area.center_x_mm,
            area.center_y_mm,
            area.width_mm,
            area.height_mm,
            area.rotation_deg,
            area.layer,
            area.text,
            area.font_face,
            area.font_size_pt,
            area.bold,
            area.italic,
            area.underline,
            area.color,
            area.align,
            area.background_color,
            area.background_alpha,
            area.margin_mm,
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
}

/// Saves everything about a text area but its id, GUID and album.
pub fn update_text_area(conn: &Connection, area: &TextAreaRecord) -> Result<(), DbError> {
    write_text_area(conn, area)
}

/// Saves several text areas in one transaction (rescaling on a paper change).
pub fn update_text_areas(conn: &Connection, areas: &[TextAreaRecord]) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    for area in areas {
        write_text_area(&tx, area)?;
    }
    tx.commit().map_err(DbError::Sqlite)
}

/// Deletes one text area.
pub fn delete_text_area(conn: &Connection, id: i64) -> Result<(), DbError> {
    conn.execute("DELETE FROM album_text_areas WHERE id = ?1", rusqlite::params![id]).map_err(DbError::Sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn_with_album() -> (Connection, i64) {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::apply(&mut conn).unwrap();
        let collection = crate::db::collections::create_collection(&conn, "Trip", "", "t").unwrap();
        let album = crate::db::albums::create_album(&conn, collection, "Trip Album").unwrap();
        (conn, album)
    }

    fn text_area(album_id: i64, first_page: i64) -> TextAreaRecord {
        TextAreaRecord {
            id: 0,
            guid: String::new(),
            album_id,
            first_page,
            center_x_mm: 50.0,
            center_y_mm: 60.0,
            width_mm: 80.0,
            height_mm: 20.0,
            rotation_deg: 0.0,
            layer: 1,
            text: "Hello".to_string(),
            font_face: "Segoe UI".to_string(),
            font_size_pt: 12.0,
            bold: false,
            italic: false,
            underline: false,
            color: 0,
            align: "left".to_string(),
            background_color: 0xFFFFFF,
            background_alpha: 0,
            margin_mm: 0.0,
        }
    }

    #[test]
    fn a_created_text_area_is_listed_with_a_new_id_and_guid() {
        let (conn, album) = conn_with_album();
        let id = create_text_area(&conn, &text_area(album, 1)).unwrap();

        let listed = list_text_areas(&conn, album).unwrap();

        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].guid.len(), 36);
        assert_eq!(listed[0], TextAreaRecord { id, guid: listed[0].guid.clone(), ..text_area(album, 1) });
    }

    #[test]
    fn update_text_area_round_trips_every_column() {
        let (conn, album) = conn_with_album();
        create_text_area(&conn, &text_area(album, 1)).unwrap();
        let saved = list_text_areas(&conn, album).unwrap().remove(0);
        let changed = TextAreaRecord {
            first_page: 2,
            center_x_mm: 1.5,
            center_y_mm: 2.5,
            width_mm: 30.0,
            height_mm: 40.0,
            rotation_deg: 90.0,
            layer: 3,
            text: "Line 1\r\nLine 2".to_string(),
            font_face: "Georgia".to_string(),
            font_size_pt: 24.0,
            bold: true,
            italic: true,
            underline: true,
            color: 0xFF8000,
            align: "right".to_string(),
            background_color: 0x336699,
            background_alpha: 128,
            margin_mm: 2.5,
            ..saved
        };

        update_text_area(&conn, &changed).unwrap();

        assert_eq!(list_text_areas(&conn, album).unwrap(), vec![changed]);
    }

    #[test]
    fn update_text_areas_saves_several_at_once() {
        let (conn, album) = conn_with_album();
        create_text_area(&conn, &text_area(album, 1)).unwrap();
        create_text_area(&conn, &text_area(album, 2)).unwrap();
        let moved: Vec<TextAreaRecord> =
            list_text_areas(&conn, album).unwrap().into_iter().map(|a| TextAreaRecord { center_x_mm: 99.0, ..a }).collect();

        update_text_areas(&conn, &moved).unwrap();

        assert!(list_text_areas(&conn, album).unwrap().iter().all(|a| a.center_x_mm == 99.0));
    }

    #[test]
    fn delete_text_area_removes_only_that_one() {
        let (conn, album) = conn_with_album();
        let a = create_text_area(&conn, &text_area(album, 1)).unwrap();
        let b = create_text_area(&conn, &text_area(album, 1)).unwrap();

        delete_text_area(&conn, a).unwrap();

        let ids: Vec<i64> = list_text_areas(&conn, album).unwrap().iter().map(|t| t.id).collect();
        assert_eq!(ids, vec![b]);
    }

    #[test]
    fn text_areas_are_listed_per_album() {
        let (conn, album) = conn_with_album();
        let collection = crate::db::collections::create_collection(&conn, "Other", "", "o").unwrap();
        let other = crate::db::albums::create_album(&conn, collection, "Other Album").unwrap();
        create_text_area(&conn, &text_area(album, 1)).unwrap();
        create_text_area(&conn, &text_area(other, 1)).unwrap();

        assert_eq!(list_text_areas(&conn, album).unwrap().len(), 1);
        assert_eq!(list_text_areas(&conn, other).unwrap().len(), 1);
    }

    #[test]
    fn deleting_the_album_deletes_its_text_areas() {
        let (conn, album) = conn_with_album();
        create_text_area(&conn, &text_area(album, 1)).unwrap();

        crate::db::albums::delete_album(&conn, album).unwrap();

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM album_text_areas", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
    }
}
