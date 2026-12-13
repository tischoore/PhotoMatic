//! PhotoMatic's central library database — the user's own data shared by every project:
//! app settings, File > Recent Projects, the design library (`designs`) and every paper size
//! (`papers`). It lives at `settings::library_path()`. Projects never reference it by
//! id, so a project folder copied to another PC still opens with an empty library.

mod designs;
mod migrations;
mod papers;

pub use designs::LibraryDesign;

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};

use crate::db::models::PaperSize;
use crate::db::DbError;

/// Adds an album's paper to the library at `settings::library_path()` if it isn't there (by key
/// or name) — opening an album brings back a paper size that was deleted. Returns whether it was
/// added; a library that can't be opened adds nothing.
pub fn ensure_album_paper(paper: &PaperSize) -> bool {
    LibraryDb::open(&crate::settings::library_path()).and_then(|db| db.ensure_paper(paper)).unwrap_or(false)
}

/// Every paper size in the library at `settings::library_path()`, or none if it can't be read
/// (an album's own paper is still listed for it: `album_layout::paper_choices`).
pub fn load_papers() -> Vec<PaperSize> {
    LibraryDb::open(&crate::settings::library_path()).and_then(|db| db.papers()).unwrap_or_default()
}

pub struct LibraryDb {
    conn: Connection,
    created: bool,
}

impl LibraryDb {
    /// Opens (creating if needed) the library database at `path`, migrating it to the latest
    /// schema. WAL mode lets two running PhotoMatic instances share it.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    /// Deletes the library database at `path` (with its WAL files) and creates it afresh, empty:
    /// no settings, recent projects, designs or paper sizes. Fails — leaving it as it was — when
    /// it can't be deleted, typically because PhotoMatic is running and has it open.
    pub fn reset(path: &Path) -> Result<Self, DbError> {
        for suffix in ["", "-wal", "-shm"] {
            let mut file = path.as_os_str().to_owned();
            file.push(suffix);
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    return Err(DbError::Io(std::io::Error::new(
                        err.kind(),
                        format!("could not delete {} ({err}). Is PhotoMatic running? Close it and try again.", PathBuf::from(file).display()),
                    )))
                }
            }
        }
        Self::open(path)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self, DbError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, DbError> {
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        migrations::apply(&mut conn)?;
        Ok(LibraryDb { conn, created: version == 0 })
    }

    /// Whether this open created the database (it had no schema yet) — the cue for a one-time
    /// import of older settings.
    pub fn was_created(&self) -> bool {
        self.created
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, DbError> {
        self.conn
            .query_row("SELECT value FROM app_settings WHERE key = ?1", [key], |row| row.get(0))
            .optional()
            .map_err(DbError::Sqlite)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), DbError> {
        self.conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }

    /// A boolean setting; `default` when unset or unreadable.
    pub fn get_bool(&self, key: &str, default: bool) -> Result<bool, DbError> {
        Ok(match self.get_setting(key)?.as_deref() {
            Some("true") => true,
            Some("false") => false,
            _ => default,
        })
    }

    pub fn set_bool(&self, key: &str, value: bool) -> Result<(), DbError> {
        self.set_setting(key, if value { "true" } else { "false" })
    }

    /// Every design in the library, by name.
    pub fn list_designs(&self) -> Result<Vec<LibraryDesign>, DbError> {
        designs::list(&self.conn)
    }

    /// The library design called `name` of `kind`, if any.
    pub fn find_design(&self, name: &str, kind: &str) -> Result<Option<i64>, DbError> {
        designs::find(&self.conn, name, kind)
    }

    /// Saves a design (replacing one with the same name and kind); see `designs::save`.
    pub fn save_design(&self, name: &str, kind: &str, page_mm: (f64, f64), areas: &[crate::db::models::DesignAreaRecord]) -> Result<i64, DbError> {
        designs::save(&self.conn, name, kind, page_mm, areas)
    }

    /// A library design with its photo areas.
    pub fn design(&self, id: i64) -> Result<Option<(LibraryDesign, Vec<crate::db::models::DesignAreaRecord>)>, DbError> {
        designs::get(&self.conn, id)
    }

    /// Every paper size: the standard ones in order, then the user's own.
    pub fn papers(&self) -> Result<Vec<PaperSize>, DbError> {
        papers::list(&self.conn)
    }

    /// Fills in the standard paper sizes that are missing; returns how many there are now.
    pub fn seed_default_papers(&self) -> Result<usize, DbError> {
        papers::seed_defaults(&self.conn)
    }

    /// Adds an album's paper unless one with its key or name is there; see `papers::ensure`.
    pub fn ensure_paper(&self, paper: &PaperSize) -> Result<bool, DbError> {
        papers::ensure(&self.conn, paper)
    }

    /// Adds a (validated) paper size; see `papers::add`.
    pub fn add_paper(&self, name: &str, width_mm: f64, height_mm: f64) -> Result<PaperSize, DbError> {
        papers::add(&self.conn, name, width_mm, height_mm)
    }

    pub fn delete_paper(&self, key: &str) -> Result<(), DbError> {
        papers::delete(&self.conn, key)
    }

    /// File > Recent Projects, newest first.
    pub fn recent_projects(&self) -> Result<Vec<PathBuf>, DbError> {
        let mut stmt = self.conn.prepare("SELECT path FROM recent_projects ORDER BY position")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.map(|r| r.map(PathBuf::from).map_err(DbError::Sqlite)).collect()
    }

    /// Replaces the whole Recent Projects list (newest first) in one transaction.
    pub fn set_recent_projects(&mut self, paths: &[PathBuf]) -> Result<(), DbError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM recent_projects", [])?;
        for (position, path) in paths.iter().enumerate() {
            tx.execute(
                "INSERT OR IGNORE INTO recent_projects (position, path) VALUES (?1, ?2)",
                rusqlite::params![position as i64, path.to_string_lossy()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_library_reports_it_was_created() {
        assert!(LibraryDb::open_in_memory().unwrap().was_created());
    }

    #[test]
    fn reopening_an_existing_library_is_not_a_creation() {
        let path = std::env::temp_dir().join(format!("photomatic-test-{}-library.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        assert!(LibraryDb::open(&path).unwrap().was_created());
        assert!(!LibraryDb::open(&path).unwrap().was_created());
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn reset_gives_an_empty_library() {
        let path = std::env::temp_dir().join(format!("photomatic-test-{}-reset.sqlite3", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut db = LibraryDb::open(&path).unwrap();
            db.set_setting("fullscreen", "true").unwrap();
            db.set_recent_projects(&[PathBuf::from(r"C:\a.json")]).unwrap();
            db.seed_default_papers().unwrap();
        }

        let db = LibraryDb::reset(&path).unwrap();

        assert!(db.was_created());
        assert_eq!(db.get_setting("fullscreen").unwrap(), None);
        assert!(db.recent_projects().unwrap().is_empty());
        assert!(db.papers().unwrap().is_empty());
        drop(db);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    #[test]
    fn settings_round_trip_and_overwrite() {
        let db = LibraryDb::open_in_memory().unwrap();
        assert_eq!(db.get_setting("theme").unwrap(), None);
        db.set_setting("theme", "dark").unwrap();
        db.set_setting("theme", "light").unwrap();
        assert_eq!(db.get_setting("theme").unwrap().as_deref(), Some("light"));
    }

    #[test]
    fn bool_settings_fall_back_to_the_default_when_unset() {
        let db = LibraryDb::open_in_memory().unwrap();
        assert!(db.get_bool("flag", true).unwrap());
        db.set_bool("flag", false).unwrap();
        assert!(!db.get_bool("flag", true).unwrap());
    }

    #[test]
    fn recent_projects_keep_their_order_when_replaced() {
        let mut db = LibraryDb::open_in_memory().unwrap();
        db.set_recent_projects(&[PathBuf::from(r"C:\a.json"), PathBuf::from(r"C:\b.json")]).unwrap();
        db.set_recent_projects(&[PathBuf::from(r"C:\b.json"), PathBuf::from(r"C:\a.json")]).unwrap();
        assert_eq!(db.recent_projects().unwrap(), vec![PathBuf::from(r"C:\b.json"), PathBuf::from(r"C:\a.json")]);
    }
}
