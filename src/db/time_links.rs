//! Set Time Correction's camera links and master camera (`time_correction::CameraLink`), kept in
//! the project database so the alignment survives reopening and re-reading metadata.

use chrono::Duration;
use rusqlite::Connection;

use super::DbError;
use crate::time_correction::{Camera, CameraLink};

/// A camera as stored: `''` for the project root.
fn stored(camera: &Camera) -> &str {
    camera.as_deref().unwrap_or("")
}

fn loaded(dir: String) -> Camera {
    (!dir.is_empty()).then_some(dir)
}

pub fn list_links(conn: &Connection) -> Result<Vec<CameraLink>, DbError> {
    let mut stmt = conn
        .prepare("SELECT dir_a, dir_b, key_a, key_b, offset_seconds FROM camera_time_links ORDER BY dir_a, dir_b")
        .map_err(DbError::Sqlite)?;
    let rows = stmt
        .query_map([], |row| {
            Ok(CameraLink {
                a: loaded(row.get(0)?),
                b: loaded(row.get(1)?),
                key_a: row.get(2)?,
                key_b: row.get(3)?,
                offset: Duration::seconds(row.get(4)?),
            })
        })
        .map_err(DbError::Sqlite)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(DbError::Sqlite)
}

/// Makes `links` the project's links, replacing every earlier one, in one transaction.
pub fn replace_links(conn: &Connection, links: &[CameraLink]) -> Result<(), DbError> {
    let tx = conn.unchecked_transaction().map_err(DbError::Sqlite)?;
    tx.execute("DELETE FROM camera_time_links", []).map_err(DbError::Sqlite)?;
    {
        let mut stmt = tx
            .prepare("INSERT INTO camera_time_links (dir_a, dir_b, key_a, key_b, offset_seconds, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
            .map_err(DbError::Sqlite)?;
        let now = chrono::Utc::now();
        for link in links {
            stmt.execute(rusqlite::params![stored(&link.a), stored(&link.b), link.key_a, link.key_b, link.offset.num_seconds(), now])
                .map_err(DbError::Sqlite)?;
        }
    }
    tx.commit().map_err(DbError::Sqlite)
}

/// The chosen master camera, or `None` when none has been chosen.
pub fn master(conn: &Connection) -> Result<Option<Camera>, DbError> {
    let dir: Option<String> = conn.query_row("SELECT time_master_dir FROM project_settings WHERE id = 1", [], |row| row.get(0)).map_err(DbError::Sqlite)?;
    Ok(dir.map(loaded))
}

/// Chooses the master camera (`None`: none chosen).
pub fn set_master(conn: &Connection, master: Option<&Camera>) -> Result<(), DbError> {
    conn.execute("UPDATE project_settings SET time_master_dir = ?1 WHERE id = 1", rusqlite::params![master.map(stored)])
        .map_err(DbError::Sqlite)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migrated_conn() -> Connection {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::apply(&mut conn).unwrap();
        conn
    }

    #[test]
    fn links_and_the_master_are_kept() {
        let conn = migrated_conn();
        assert!(list_links(&conn).unwrap().is_empty());
        assert_eq!(master(&conn).unwrap(), None);

        let links = vec![
            CameraLink { a: None, b: Some("50D".into()), key_a: "r".into(), key_b: "c".into(), offset: Duration::seconds(-90) },
            CameraLink { a: Some("50D".into()), b: Some("Pixel7".into()), key_a: "c".into(), key_b: "p".into(), offset: Duration::seconds(3600) },
        ];
        replace_links(&conn, &links).unwrap();
        assert_eq!(list_links(&conn).unwrap(), links, "the root camera round-trips");
        replace_links(&conn, &links[1..]).unwrap();
        assert_eq!(list_links(&conn).unwrap(), links[1..].to_vec());

        set_master(&conn, Some(&None)).unwrap();
        assert_eq!(master(&conn).unwrap(), Some(None), "the root can be the master");
        set_master(&conn, Some(&Some("50D".into()))).unwrap();
        assert_eq!(master(&conn).unwrap(), Some(Some("50D".into())));
        set_master(&conn, None).unwrap();
        assert_eq!(master(&conn).unwrap(), None);
    }
}
