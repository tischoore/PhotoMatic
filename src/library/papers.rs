//! Every paper size PhotoMatic offers (`paper_sizes`): the standard ones, filled in by
//! `seed_defaults` (`initialize_photomatic_settings_db`, or PhotoMatic's first start), and the
//! user's own. All are equal — any may be deleted; albums keep their own copy of their paper.

use rusqlite::Connection;

use crate::db::models::PaperSize;
use crate::db::{new_guid, DbError};
use crate::paper_defaults::DEFAULT_PAPER_SIZES;

/// The prefix of the key of a paper size the user added, telling it apart from the standard
/// keys ("A4", "LETTER", ...).
const CUSTOM_KEY_PREFIX: &str = "custom:";

/// Every paper size: the standard ones in their usual order, then the user's own by name.
pub fn list(conn: &Connection) -> Result<Vec<PaperSize>, DbError> {
    let mut stmt =
        conn.prepare("SELECT key, name, width_mm, height_mm FROM paper_sizes ORDER BY position, name COLLATE NOCASE")?;
    let rows = stmt.query_map([], |row| Ok(PaperSize { key: row.get(0)?, name: row.get(1)?, width_mm: row.get(2)?, height_mm: row.get(3)? }))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Adds every standard paper size (`paper_defaults`) that isn't there yet — by key or by name —
/// in their usual order. Returns how many paper sizes there are afterwards.
pub fn seed_defaults(conn: &Connection) -> Result<usize, DbError> {
    let tx = conn.unchecked_transaction()?;
    for (position, paper) in DEFAULT_PAPER_SIZES.iter().enumerate() {
        tx.execute(
            "INSERT OR IGNORE INTO paper_sizes (key, name, width_mm, height_mm, created_at, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![paper.key, paper.name, paper.width_mm, paper.height_mm, chrono::Utc::now(), position as i64],
        )?;
    }
    tx.commit()?;
    Ok(list(conn)?.len())
}

/// Adds `paper` (an album's own copy of the paper it's on) unless a paper size with its key or
/// its name is already there. A standard size goes back to its usual place in the list. Returns
/// whether it was added.
pub fn ensure(conn: &Connection, paper: &PaperSize) -> Result<bool, DbError> {
    let position = DEFAULT_PAPER_SIZES.iter().position(|p| p.key == paper.key).map_or(1_000_000, |i| i as i64);
    let added = conn.execute(
        "INSERT OR IGNORE INTO paper_sizes (key, name, width_mm, height_mm, created_at, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![paper.key, paper.name, paper.width_mm, paper.height_mm, chrono::Utc::now(), position],
    )?;
    Ok(added == 1)
}

/// Adds a paper size the user defined (checked by `album_layout::parse_paper_size`) with a new
/// key, and returns it.
pub fn add(conn: &Connection, name: &str, width_mm: f64, height_mm: f64) -> Result<PaperSize, DbError> {
    let paper = PaperSize { key: format!("{CUSTOM_KEY_PREFIX}{}", new_guid()), name: name.to_string(), width_mm, height_mm };
    conn.execute(
        "INSERT INTO paper_sizes (key, name, width_mm, height_mm, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![paper.key, paper.name, paper.width_mm, paper.height_mm, chrono::Utc::now()],
    )?;
    Ok(paper)
}

/// Deletes a paper size. Albums already on it keep their own copy (`AlbumRecord::paper`).
pub fn delete(conn: &Connection, key: &str) -> Result<(), DbError> {
    conn.execute("DELETE FROM paper_sizes WHERE key = ?1", [key])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::LibraryDb;
    use crate::paper_defaults::default_for_key;

    #[test]
    fn a_new_library_has_no_paper_sizes() {
        let db = LibraryDb::open_in_memory().unwrap();
        assert!(list(&db.conn).unwrap().is_empty());
    }

    #[test]
    fn seeding_adds_the_standard_sizes_in_order_once() {
        let db = LibraryDb::open_in_memory().unwrap();
        add(&db.conn, "Album", 200.0, 250.0).unwrap();
        assert_eq!(seed_defaults(&db.conn).unwrap(), DEFAULT_PAPER_SIZES.len() + 1);
        assert_eq!(seed_defaults(&db.conn).unwrap(), DEFAULT_PAPER_SIZES.len() + 1, "seeding twice adds nothing");

        let papers = list(&db.conn).unwrap();
        let keys: Vec<&str> = papers.iter().take(DEFAULT_PAPER_SIZES.len()).map(|p| p.key.as_str()).collect();
        assert_eq!(keys, DEFAULT_PAPER_SIZES.iter().map(|p| p.key).collect::<Vec<_>>());
        assert_eq!(papers.last().unwrap().name, "Album", "the user's own come after the standard sizes");
    }

    #[test]
    fn a_deleted_standard_size_is_put_back_in_its_place() {
        let db = LibraryDb::open_in_memory().unwrap();
        seed_defaults(&db.conn).unwrap();
        delete(&db.conn, "A4").unwrap();
        assert!(list(&db.conn).unwrap().iter().all(|p| p.key != "A4"));

        assert!(ensure(&db.conn, &default_for_key("A4").unwrap()).unwrap());
        assert!(!ensure(&db.conn, &default_for_key("A4").unwrap()).unwrap(), "already there");
        assert_eq!(list(&db.conn).unwrap()[4].key, "A4");
    }

    #[test]
    fn an_albums_paper_is_not_added_under_a_name_already_taken() {
        let db = LibraryDb::open_in_memory().unwrap();
        add(&db.conn, "Photo book", 200.0, 250.0).unwrap();
        let other = PaperSize { key: "custom:other".into(), name: "PHOTO BOOK".into(), width_mm: 300.0, height_mm: 300.0 };
        assert!(!ensure(&db.conn, &other).unwrap());
        assert_eq!(list(&db.conn).unwrap().len(), 1);
    }

    #[test]
    fn paper_sizes_are_added_and_deleted() {
        let db = LibraryDb::open_in_memory().unwrap();
        let a = add(&db.conn, "Square", 210.0, 210.0).unwrap();
        assert!(a.key.starts_with(CUSTOM_KEY_PREFIX));
        assert!(add(&db.conn, "SQUARE", 300.0, 300.0).is_err(), "names are unique");
        delete(&db.conn, &a.key).unwrap();
        assert!(list(&db.conn).unwrap().is_empty());
    }
}
