//! Stored photo thumbnails: a small JPEG (`THUMB_MAX` px on the long side) of each photo, kept
//! in its own SQLite file beside the project database (`cache_path`) so the project database
//! stays small and the thumbnails can be deleted and regenerated at will. A thumbnail is the
//! photo as it is on disk — rotation and color correction are applied when it's drawn
//! (`image_viewer::decode_bytes_and_fit`), so editing a photo never makes it stale; a changed
//! file does, noticed by its size and modified time (`FileStamp`). Made by Edit > Generate
//! Thumbnails, and on demand by the views that use them (Set Time Correction).

mod migrations;

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::db::DbError;

/// A thumbnail's longest side, in pixels — about the Album Pages overview's thumbnail size.
pub const THUMB_MAX: u32 = 200;

/// The JPEG quality thumbnails are stored at.
const JPEG_QUALITY: f32 = 0.85;

/// How many new thumbnails are written per transaction while generating.
pub const WRITE_BATCH: usize = 50;

/// Which version of a file a thumbnail was made from: its size in bytes and its modified time
/// in seconds since 1970.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub size: i64,
    pub modified: i64,
}

/// A stored thumbnail: its size in pixels and its JPEG, `None` when the photo couldn't be
/// decoded.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredThumb {
    pub stamp: FileStamp,
    pub size: (u32, u32),
    pub jpeg: Option<Vec<u8>>,
}

/// A thumbnail to store for `key`.
#[derive(Debug, Clone, PartialEq)]
pub struct NewThumb {
    pub key: String,
    pub thumb: StoredThumb,
}

/// The thumbnail file belonging to the project database at `db_path`:
/// `Trip.sqlite3` → `Trip.thumbs.sqlite3`.
pub fn cache_path(db_path: &Path) -> PathBuf {
    let stem = db_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "photomatic".into());
    db_path.with_file_name(format!("{stem}.thumbs.sqlite3"))
}

/// A `source` (width, height) image fitted inside `max` × `max`, keeping its shape and never
/// enlarged; at least 1 × 1.
pub fn thumb_size(source: (u32, u32), max: u32) -> (u32, u32) {
    let (w, h) = (source.0.max(1), source.1.max(1));
    let long = w.max(h);
    if long <= max {
        return (w, h);
    }
    let scale = max as f64 / long as f64;
    (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1))
}

/// Whether a photo needs a (new) thumbnail: none is stored, or its file has changed since.
pub fn needs_thumbnail(stored: Option<FileStamp>, file: FileStamp) -> bool {
    stored != Some(file)
}

/// The file's current stamp, or `None` if it can't be read.
pub fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    Some(FileStamp { size: meta.len() as i64, modified })
}

/// Makes the thumbnail of the photo at `path` (as it is on disk, no corrections): `None` for its
/// JPEG when it can't be decoded. `None` altogether when the file can't be read.
pub fn make_thumbnail(decoder: &native_windows_gui::ImageDecoder, path: &Path) -> Option<StoredThumb> {
    let stamp = file_stamp(path)?;
    let unreadable = StoredThumb { stamp, size: (0, 0), jpeg: None };
    let made = (|| {
        let source = decoder.from_filename(&path.to_string_lossy()).ok()?;
        let frame = source.frame(0).ok()?;
        let (w, h) = thumb_size(frame.size(), THUMB_MAX);
        let scaled = if (w, h) == frame.size() { frame } else { decoder.resize_image(&frame, [w, h]).ok()? };
        let jpeg = crate::export::encode_jpeg_bytes(decoder, &scaled, JPEG_QUALITY).ok()?;
        Some(StoredThumb { stamp, size: (w, h), jpeg: Some(jpeg) })
    })();
    Some(made.unwrap_or(unreadable))
}

/// When a camera directory's thumbnails were last brought up to date, and for how many photos.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectoryRun {
    pub generated_at: chrono::DateTime<chrono::Utc>,
    pub photo_count: usize,
}

/// The Properties pane's thumbnail line for a camera directory.
pub fn directory_status_text(run: Option<&DirectoryRun>) -> String {
    match run {
        None => "Thumbnails: not generated".to_string(),
        Some(run) => format!(
            "Thumbnails: {} ({} photo{})",
            run.generated_at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"),
            run.photo_count,
            if run.photo_count == 1 { "" } else { "s" }
        ),
    }
}

/// Photo counts per camera (top-level) directory of `dirs` (each photo's `toplevel_dir`);
/// photos directly in the source directory have none and aren't counted.
pub fn directory_counts<'a>(dirs: impl IntoIterator<Item = Option<&'a str>>) -> Vec<(String, usize)> {
    let mut counts: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for dir in dirs.into_iter().flatten() {
        *counts.entry(dir.to_string()).or_default() += 1;
    }
    counts.into_iter().collect()
}

/// What a Generate Thumbnails run did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GenerateOutcome {
    /// New or remade thumbnails.
    pub made: usize,
    /// Photos whose thumbnail was already up to date.
    pub up_to_date: usize,
    /// Photos that couldn't be decoded (e.g. a RAW format Windows has no codec for).
    pub unreadable: usize,
    /// Photos whose file is missing.
    pub missing: usize,
    pub cancelled: bool,
}

/// The status bar's line while generating — for one camera directory, or (`None`) every photo.
pub fn progress_text(scope: Option<&str>, done: usize, total: usize) -> String {
    match scope {
        Some(dir) => format!("Updating thumbnails for {dir}: {done} of {total}\u{2026}"),
        None => format!("Generating thumbnails: {done} of {total}\u{2026}"),
    }
}

/// The status bar's line when a run ends.
pub fn summary_text(outcome: &GenerateOutcome) -> String {
    if outcome.cancelled {
        return "Generating thumbnails was stopped; run it again to finish.".to_string();
    }
    let mut parts = vec![format!("{} made", outcome.made), format!("{} already up to date", outcome.up_to_date)];
    if outcome.unreadable > 0 {
        parts.push(format!("{} couldn't be read", outcome.unreadable));
    }
    if outcome.missing > 0 {
        parts.push(format!("{} missing", outcome.missing));
    }
    format!("Thumbnails: {}.", parts.join(", "))
}

/// The thumbnail database.
pub struct ThumbnailDb {
    conn: Connection,
}

impl ThumbnailDb {
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    #[cfg(test)]
    fn open_in_memory() -> Result<Self, DbError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self, DbError> {
        // Another thread may be writing (generation while a dialog reads): wait for it briefly.
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        migrations::apply(&mut conn)?;
        Ok(ThumbnailDb { conn })
    }

    /// The stored thumbnail of `key`, if any.
    pub fn get(&self, key: &str) -> Result<Option<StoredThumb>, DbError> {
        let mut stmt = self.conn.prepare_cached("SELECT source_size, source_modified, width, height, jpeg FROM thumbnails WHERE image_key = ?1")?;
        let mut rows = stmt.query([key])?;
        let Some(row) = rows.next()? else { return Ok(None) };
        Ok(Some(StoredThumb {
            stamp: FileStamp { size: row.get(0)?, modified: row.get(1)? },
            size: (row.get(2)?, row.get(3)?),
            jpeg: row.get(4)?,
        }))
    }

    /// Stores `thumbs` (replacing older ones of the same photos) in one transaction.
    pub fn put_many(&self, thumbs: &[NewThumb]) -> Result<(), DbError> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO thumbnails (image_key, source_size, source_modified, width, height, jpeg, created_at) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for t in thumbs {
                stmt.execute(rusqlite::params![
                    t.key,
                    t.thumb.stamp.size,
                    t.thumb.stamp.modified,
                    t.thumb.size.0,
                    t.thumb.size.1,
                    t.thumb.jpeg,
                    chrono::Utc::now()
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Records that the thumbnails of each (camera directory, photo count) in `dirs` are now up to date.
    pub fn record_directories(&self, dirs: &[(String, usize)]) -> Result<(), DbError> {
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut stmt = tx.prepare_cached("INSERT OR REPLACE INTO thumbnail_directories (toplevel_dir, generated_at, photo_count) VALUES (?1, ?2, ?3)")?;
            let now = chrono::Utc::now();
            for (dir, count) in dirs {
                stmt.execute(rusqlite::params![dir, now, *count as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// When the thumbnails of camera directory `dir` were last brought up to date.
    pub fn directory_run(&self, dir: &str) -> Result<Option<DirectoryRun>, DbError> {
        let mut stmt = self.conn.prepare_cached("SELECT generated_at, photo_count FROM thumbnail_directories WHERE toplevel_dir = ?1")?;
        let mut rows = stmt.query([dir])?;
        let Some(row) = rows.next()? else { return Ok(None) };
        Ok(Some(DirectoryRun { generated_at: row.get(0)?, photo_count: row.get::<_, i64>(1)? as usize }))
    }

    /// Every stored thumbnail's file stamp, by image key — what generation compares against.
    pub fn stamps(&self) -> Result<HashMap<String, FileStamp>, DbError> {
        let mut stmt = self.conn.prepare("SELECT image_key, source_size, source_modified FROM thumbnails")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, FileStamp { size: row.get(1)?, modified: row.get(2)? })))?;
        rows.collect::<Result<HashMap<_, _>, _>>().map_err(DbError::Sqlite)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thumb(size: i64, jpeg: Option<Vec<u8>>) -> StoredThumb {
        StoredThumb { stamp: FileStamp { size, modified: 1_700_000_000 }, size: (200, 150), jpeg }
    }

    #[test]
    fn the_thumbnail_file_sits_beside_the_project_database() {
        assert_eq!(cache_path(Path::new(r"C:\p\Trip.sqlite3")), PathBuf::from(r"C:\p\Trip.thumbs.sqlite3"));
    }

    #[test]
    fn thumbnails_keep_their_shape_and_are_never_enlarged() {
        assert_eq!(thumb_size((6000, 4000), 200), (200, 133));
        assert_eq!(thumb_size((4000, 6000), 200), (133, 200));
        assert_eq!(thumb_size((120, 80), 200), (120, 80));
        assert_eq!(thumb_size((0, 0), 200), (1, 1));
    }

    #[test]
    fn a_thumbnail_is_needed_when_missing_or_the_file_changed() {
        let stamp = FileStamp { size: 10, modified: 5 };
        assert!(needs_thumbnail(None, stamp));
        assert!(needs_thumbnail(Some(FileStamp { size: 11, modified: 5 }), stamp));
        assert!(needs_thumbnail(Some(FileStamp { size: 10, modified: 6 }), stamp));
        assert!(!needs_thumbnail(Some(stamp), stamp));
    }

    #[test]
    fn thumbnails_are_stored_replaced_and_listed() {
        let db = ThumbnailDb::open_in_memory().unwrap();
        db.put_many(&[NewThumb { key: "a".into(), thumb: thumb(1, Some(vec![1, 2, 3])) }, NewThumb { key: "b".into(), thumb: thumb(2, None) }]).unwrap();
        assert_eq!(db.get("a").unwrap(), Some(thumb(1, Some(vec![1, 2, 3]))));
        assert_eq!(db.get("b").unwrap().unwrap().jpeg, None, "an unreadable photo is remembered");
        assert_eq!(db.get("c").unwrap(), None);

        db.put_many(&[NewThumb { key: "a".into(), thumb: thumb(9, Some(vec![4])) }]).unwrap();
        assert_eq!(db.get("a").unwrap().unwrap().jpeg, Some(vec![4]));
        let stamps = db.stamps().unwrap();
        assert_eq!((stamps.len(), stamps["a"].size, stamps["b"].size), (2, 9, 2));
    }

    #[test]
    fn progress_and_summary_read_naturally() {
        assert_eq!(progress_text(None, 3, 10), "Generating thumbnails: 3 of 10\u{2026}");
        assert_eq!(progress_text(Some("50D"), 3, 10), "Updating thumbnails for 50D: 3 of 10\u{2026}");
        let outcome = GenerateOutcome { made: 5, up_to_date: 2, unreadable: 1, missing: 0, cancelled: false };
        assert_eq!(summary_text(&outcome), "Thumbnails: 5 made, 2 already up to date, 1 couldn't be read.");
        assert!(summary_text(&GenerateOutcome { cancelled: true, ..outcome }).contains("stopped"));
    }

    #[test]
    fn each_camera_directory_remembers_when_its_thumbnails_were_made() {
        let db = ThumbnailDb::open_in_memory().unwrap();
        assert_eq!(db.directory_run("50D").unwrap(), None);
        db.record_directories(&[("50D".into(), 12), ("350D".into(), 3)]).unwrap();
        assert_eq!(db.directory_run("50D").unwrap().unwrap().photo_count, 12);
        db.record_directories(&[("50D".into(), 13)]).unwrap();
        assert_eq!(db.directory_run("50D").unwrap().unwrap().photo_count, 13);
        assert_eq!(db.directory_run("350D").unwrap().unwrap().photo_count, 3, "other directories are kept");
    }

    #[test]
    fn photos_are_counted_per_camera_directory() {
        let counts = directory_counts([Some("50D"), None, Some("350D"), Some("50D")]);
        assert_eq!(counts, vec![("350D".to_string(), 1), ("50D".to_string(), 2)]);
    }

    #[test]
    fn a_directory_says_whether_and_when_its_thumbnails_were_made() {
        assert_eq!(directory_status_text(None), "Thumbnails: not generated");
        let run = DirectoryRun { generated_at: chrono::Utc::now(), photo_count: 1 };
        let text = directory_status_text(Some(&run));
        assert!(text.starts_with("Thumbnails: ") && text.ends_with("(1 photo)"), "{text}");
    }

    #[test]
    fn a_made_thumbnail_decodes_back_at_its_size() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("Assets").join("PhotoMatic.ico");
        unsafe {
            winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
        }
        let decoder = native_windows_gui::ImageDecoder::new().unwrap();
        let made = make_thumbnail(&decoder, &path).unwrap();
        let jpeg = made.jpeg.expect("the icon decodes");
        assert!(made.size.0 <= THUMB_MAX && made.size.1 <= THUMB_MAX);
        let source = decoder.from_stream(&jpeg).unwrap();
        assert_eq!(source.frame(0).unwrap().size(), made.size);
        assert!(crate::image_viewer::decode_bytes_and_fit(&decoder, &jpeg, (64, 64), 90, None).is_some());
    }
}
