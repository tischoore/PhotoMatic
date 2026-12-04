//! The `album_settings` table: one row per photo album, each tied to the collection it was
//! created from and identified by a GUID for later album features to refer to.

use rusqlite::{Connection, OptionalExtension};

use super::models::AlbumRecord;
use super::DbError;

const ALBUM_COLUMNS: &str =
    "id, guid, collection_id, name, paper_size, orientation, margin_mm, page_count, page_limit, double_sided, current_page, settings_locked";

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
    })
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

/// Creates an album for `collection_id` with every other setting at its default (A4,
/// portrait, 10 mm safe margin, no page limit, double-sided, one page) and a new GUID —
/// backs the collection context menu's Create Album. Returns the new album's id.
pub fn create_album(conn: &Connection, collection_id: i64, name: &str) -> Result<i64, DbError> {
    conn.execute(
        "INSERT INTO album_settings (guid, collection_id, name, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![new_guid(), collection_id, name, chrono::Utc::now()],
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
         page_limit = ?7, double_sided = ?8, current_page = ?9, settings_locked = ?10 WHERE id = ?1",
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
        ],
    )
    .map_err(DbError::Sqlite)?;
    Ok(())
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
        assert_eq!(album.guid.len(), 36);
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
        album.orientation = "landscape".to_string();
        album.margin_mm = 12.5;
        album.page_count = 8;
        album.page_limit = Some(8);
        album.double_sided = false;
        album.current_page = 5;
        album.settings_locked = true;

        update_album(&conn, &album).unwrap();

        assert_eq!(get_album(&conn, id).unwrap().unwrap(), album);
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
