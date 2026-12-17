use std::sync::OnceLock;

use rusqlite_migration::{Migrations, M};

fn migrations() -> &'static Migrations<'static> {
    static MIGRATIONS: OnceLock<Migrations> = OnceLock::new();
    MIGRATIONS.get_or_init(|| {
        Migrations::new(vec![
            M::up(include_str!("migrations/0001_initial.sql")),
            M::up(include_str!("migrations/0002_add_image_toplevel_dir.sql")),
            M::up(include_str!("migrations/0003_add_image_exif_metadata.sql")),
            M::up(include_str!("migrations/0004_add_events.sql")),
            M::up(include_str!("migrations/0005_add_image_gps.sql")),
            M::up(include_str!("migrations/0006_reset_metadata_read_at_for_gps_backfill.sql")),
            M::up(include_str!("migrations/0007_add_event_title.sql")),
            M::up(include_str!("migrations/0008_add_image_linked_key.sql")),
            M::up(include_str!("migrations/0009_add_collections.sql")),
            M::up(include_str!("migrations/0010_add_collection_shortcut.sql")),
            M::up(include_str!("migrations/0011_add_image_rotation.sql")),
            M::up(include_str!("migrations/0012_add_collection_current_image.sql")),
            M::up(include_str!("migrations/0013_add_image_color_correction.sql")),
            M::up(include_str!("migrations/0014_add_image_corrected_date_taken.sql")),
            M::up(include_str!("migrations/0015_add_image_color_blend.sql")),
            M::up(include_str!("migrations/0016_add_album_settings.sql")),
            M::up(include_str!("migrations/0017_add_album_designs.sql")),
            M::up(include_str!("migrations/0018_add_album_area_photos.sql")),
            M::up(include_str!("migrations/0019_add_area_photo_crop.sql")),
            M::up(include_str!("migrations/0020_add_area_corner_radius.sql")),
            M::up(include_str!("migrations/0021_add_area_border.sql")),
            M::up(include_str!("migrations/0022_add_album_text_areas.sql")),
            M::up(include_str!("migrations/0023_add_album_settings_locked.sql")),
            M::up(include_str!("migrations/0024_add_album_design_name_default.sql")),
            M::up(include_str!("migrations/0025_add_album_area_defaults.sql")),
            M::up(include_str!("migrations/0026_add_album_custom_paper.sql")),
            M::up(include_str!("migrations/0027_album_paper_snapshot.sql")),
            M::up(include_str!("migrations/0028_camera_time_links.sql")),
            M::up(include_str!("migrations/0029_drop_events.sql")),
            M::up(include_str!("migrations/0030_add_text_area_background.sql")),
            // M::up(include_str!("migrations/0031_....sql")),  <- next migration goes here
        ])
    })
}

pub fn apply(conn: &mut rusqlite::Connection) -> Result<(), rusqlite_migration::Error> {
    migrations().to_latest(conn)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    /// Migrations through 0009 only — a real database that already existed before the
    /// `shortcut` column (migration 0010) was added, i.e. one that's sitting at schema
    /// version 9 with a `collections` row (the default collection) that predates
    /// `shortcut` entirely. This is not hypothetical: a live project database was found in
    /// exactly this state (`user_version = 9`, no `shortcut` column) after `shortcut` was
    /// first added by editing migration 0009 in place instead of via a new migration —
    /// `rusqlite_migration` tracks progress by `PRAGMA user_version`, so a database already
    /// at 9 never re-runs 0009's (changed) SQL. These tests guard the real upgrade path.
    fn migrations_through_0009() -> Migrations<'static> {
        Migrations::new(vec![
            M::up(include_str!("migrations/0001_initial.sql")),
            M::up(include_str!("migrations/0002_add_image_toplevel_dir.sql")),
            M::up(include_str!("migrations/0003_add_image_exif_metadata.sql")),
            M::up(include_str!("migrations/0004_add_events.sql")),
            M::up(include_str!("migrations/0005_add_image_gps.sql")),
            M::up(include_str!("migrations/0006_reset_metadata_read_at_for_gps_backfill.sql")),
            M::up(include_str!("migrations/0007_add_event_title.sql")),
            M::up(include_str!("migrations/0008_add_image_linked_key.sql")),
            M::up(include_str!("migrations/0009_add_collections.sql")),
        ])
    }

    #[test]
    fn upgrading_a_pre_shortcut_database_backfills_the_default_collections_shortcut_to_d() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0009().to_latest(&mut conn).unwrap();
        conn.execute("INSERT INTO collections (name, description) VALUES ('MyTrip', 'desc')", []).unwrap();

        apply(&mut conn).unwrap();

        let shortcut: String =
            conn.query_row("SELECT shortcut FROM collections WHERE name = 'MyTrip'", [], |row| row.get(0)).unwrap();
        assert_eq!(shortcut, "d");
    }

    #[test]
    fn upgrading_a_pre_shortcut_database_with_no_collections_yet_is_a_harmless_noop() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0009().to_latest(&mut conn).unwrap();

        apply(&mut conn).unwrap();

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM collections", [], |row| row.get(0)).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn the_shortcut_column_is_unique_after_migrating_a_fresh_database() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply(&mut conn).unwrap();
        conn.execute("INSERT INTO collections (name, description, shortcut) VALUES ('A', '', 'x')", []).unwrap();

        let result = conn.execute("INSERT INTO collections (name, description, shortcut) VALUES ('B', '', 'x')", []);

        assert!(result.is_err());
    }

    /// Migrations through 0013 only — a database that already existed before
    /// `corrected_date_taken` (migration 0014) was added, with a `date_taken` already
    /// populated by an earlier Generate MetaData run.
    fn migrations_through_0013() -> Migrations<'static> {
        Migrations::new(vec![
            M::up(include_str!("migrations/0001_initial.sql")),
            M::up(include_str!("migrations/0002_add_image_toplevel_dir.sql")),
            M::up(include_str!("migrations/0003_add_image_exif_metadata.sql")),
            M::up(include_str!("migrations/0004_add_events.sql")),
            M::up(include_str!("migrations/0005_add_image_gps.sql")),
            M::up(include_str!("migrations/0006_reset_metadata_read_at_for_gps_backfill.sql")),
            M::up(include_str!("migrations/0007_add_event_title.sql")),
            M::up(include_str!("migrations/0008_add_image_linked_key.sql")),
            M::up(include_str!("migrations/0009_add_collections.sql")),
            M::up(include_str!("migrations/0010_add_collection_shortcut.sql")),
            M::up(include_str!("migrations/0011_add_image_rotation.sql")),
            M::up(include_str!("migrations/0012_add_collection_current_image.sql")),
            M::up(include_str!("migrations/0013_add_image_color_correction.sql")),
        ])
    }

    #[test]
    fn upgrading_a_pre_corrected_date_taken_database_backfills_it_from_date_taken() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        conn.execute(
            "INSERT INTO images (key, path, image_type, date_taken) VALUES ('a', 'a.jpg', 'jpg', '2026-01-02 03:04:05')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let corrected_date_taken: String =
            conn.query_row("SELECT corrected_date_taken FROM images WHERE key = 'a'", [], |row| row.get(0)).unwrap();
        assert_eq!(corrected_date_taken, "2026-01-02 03:04:05");
    }

    #[test]
    fn upgrading_a_pre_corrected_date_taken_database_leaves_an_undated_image_null() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        conn.execute("INSERT INTO images (key, path, image_type) VALUES ('a', 'a.jpg', 'jpg')", []).unwrap();

        apply(&mut conn).unwrap();

        let corrected_date_taken: Option<String> =
            conn.query_row("SELECT corrected_date_taken FROM images WHERE key = 'a'", [], |row| row.get(0)).unwrap();
        assert_eq!(corrected_date_taken, None);
    }

    /// Migrations through 0013 already exercise a database that predates `color_blend`
    /// (migration 0015) — a real project could have an Auto Correct-ed photo (six clip-point
    /// columns set) from before this feature existed, which must keep looking exactly as it
    /// does today, i.e. backfill to full strength rather than the new 50% default.
    #[test]
    fn upgrading_a_pre_blend_database_backfills_existing_corrections_to_full_strength() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        conn.execute(
            "INSERT INTO images (key, path, image_type, color_black_r, color_black_g, color_black_b, \
             color_white_r, color_white_g, color_white_b) VALUES ('a', 'a.jpg', 'jpg', 1, 2, 3, 250, 251, 252)",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let color_blend: Option<f64> =
            conn.query_row("SELECT color_blend FROM images WHERE key = 'a'", [], |row| row.get(0)).unwrap();
        assert_eq!(color_blend, Some(1.0));
    }

    #[test]
    fn upgrading_a_pre_blend_database_leaves_an_uncorrected_image_null() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        conn.execute("INSERT INTO images (key, path, image_type) VALUES ('a', 'a.jpg', 'jpg')", []).unwrap();

        apply(&mut conn).unwrap();

        let color_blend: Option<f64> =
            conn.query_row("SELECT color_blend FROM images WHERE key = 'a'", [], |row| row.get(0)).unwrap();
        assert_eq!(color_blend, None);
    }

    /// A database at schema version 15 (everything before albums existed) gains an empty
    /// `album_settings` table, and its existing collections are untouched.
    #[test]
    fn upgrading_a_pre_album_database_adds_an_empty_album_settings_table() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        conn.execute_batch(include_str!("migrations/0014_add_image_corrected_date_taken.sql")).unwrap();
        conn.execute_batch(include_str!("migrations/0015_add_image_color_blend.sql")).unwrap();
        conn.pragma_update(None, "user_version", 15).unwrap();
        conn.execute("INSERT INTO collections (name, description, shortcut) VALUES ('Trip', '', 't')", []).unwrap();

        apply(&mut conn).unwrap();

        let albums: i64 = conn.query_row("SELECT COUNT(*) FROM album_settings", [], |row| row.get(0)).unwrap();
        let collections: i64 = conn.query_row("SELECT COUNT(*) FROM collections", [], |row| row.get(0)).unwrap();
        assert_eq!((albums, collections), (0, 1));
    }

    /// A database at schema version 16 (albums, but no designs yet) gains the three empty
    /// design tables, and its existing albums are untouched.
    #[test]
    fn upgrading_a_pre_design_database_adds_empty_design_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 16).unwrap();
        conn.execute("INSERT INTO collections (name, description, shortcut) VALUES ('Trip', '', 't')", []).unwrap();
        conn.execute(
            "INSERT INTO album_settings (guid, collection_id, name, created_at) VALUES ('g', 1, 'A', '2026-01-01')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let count = |table: &str| -> i64 { conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)).unwrap() };
        assert_eq!(
            (count("album_designs"), count("album_design_areas"), count("album_spread_designs"), count("album_settings")),
            (0, 0, 0, 1)
        );
    }

    #[test]
    fn upgrading_a_pre_photo_database_adds_an_empty_area_photos_table() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 17).unwrap();

        apply(&mut conn).unwrap();

        let photos: i64 = conn.query_row("SELECT COUNT(*) FROM album_area_photos", [], |r| r.get(0)).unwrap();
        assert_eq!(photos, 0);
    }

    #[test]
    fn upgrading_adds_a_default_crop_to_placed_photos() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 18).unwrap();
        // Only the placement row matters here, not the album and area it points at.
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn.execute(
            "INSERT INTO album_area_photos (album_id, first_page, area_id, image_key, created_at) VALUES (1, 2, 3, 'k', '2026-01-01')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let crop: (f64, f64, f64) =
            conn.query_row("SELECT crop_zoom, crop_x, crop_y FROM album_area_photos", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(crop, (1.0, 0.5, 0.5));
    }

    #[test]
    fn upgrading_gives_existing_areas_square_corners() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
            include_str!("migrations/0019_add_area_photo_crop.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 19).unwrap();
        // Only the area row matters here, not the design it points at.
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn.execute(
            "INSERT INTO album_design_areas (guid, design_id, center_x_mm, center_y_mm, width_mm, height_mm, layer, letter_order, created_at) \
             VALUES ('g', 1, 50, 50, 20, 20, 1, 0, '2026-01-01')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let radius: f64 = conn.query_row("SELECT corner_radius_mm FROM album_design_areas", [], |r| r.get(0)).unwrap();
        assert_eq!(radius, 0.0);
    }

    #[test]
    fn upgrading_gives_existing_areas_no_border_in_black() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
            include_str!("migrations/0019_add_area_photo_crop.sql"),
            include_str!("migrations/0020_add_area_corner_radius.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 20).unwrap();
        // Only the area row matters here, not the design it points at.
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn.execute(
            "INSERT INTO album_design_areas (guid, design_id, center_x_mm, center_y_mm, width_mm, height_mm, layer, letter_order, created_at) \
             VALUES ('g', 1, 50, 50, 20, 20, 1, 0, '2026-01-01')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let border: (f64, i64) =
            conn.query_row("SELECT border_width_mm, border_color FROM album_design_areas", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(border, (0.0, 0));
    }

    #[test]
    fn upgrading_a_pre_text_database_adds_an_empty_text_areas_table() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
            include_str!("migrations/0019_add_area_photo_crop.sql"),
            include_str!("migrations/0020_add_area_corner_radius.sql"),
            include_str!("migrations/0021_add_area_border.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 21).unwrap();

        apply(&mut conn).unwrap();

        let count: i64 = conn.query_row("SELECT COUNT(*) FROM album_text_areas", [], |r| r.get(0)).unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn upgrading_a_pre_lock_database_leaves_existing_albums_unlocked() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
            include_str!("migrations/0019_add_area_photo_crop.sql"),
            include_str!("migrations/0020_add_area_corner_radius.sql"),
            include_str!("migrations/0021_add_area_border.sql"),
            include_str!("migrations/0022_add_album_text_areas.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 22).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn.execute("INSERT INTO album_settings (guid, collection_id, name, created_at) VALUES ('g', 1, 'A', '2026-01-01')", []).unwrap();

        apply(&mut conn).unwrap();

        let locked: bool = conn.query_row("SELECT settings_locked FROM album_settings", [], |r| r.get(0)).unwrap();
        assert!(!locked);
    }

    #[test]
    fn upgrading_a_pre_default_design_database_names_the_designs_and_adds_defaults() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0013().to_latest(&mut conn).unwrap();
        for sql in [
            include_str!("migrations/0014_add_image_corrected_date_taken.sql"),
            include_str!("migrations/0015_add_image_color_blend.sql"),
            include_str!("migrations/0016_add_album_settings.sql"),
            include_str!("migrations/0017_add_album_designs.sql"),
            include_str!("migrations/0018_add_album_area_photos.sql"),
            include_str!("migrations/0019_add_area_photo_crop.sql"),
            include_str!("migrations/0020_add_area_corner_radius.sql"),
            include_str!("migrations/0021_add_area_border.sql"),
            include_str!("migrations/0022_add_album_text_areas.sql"),
            include_str!("migrations/0023_add_album_settings_locked.sql"),
        ] {
            conn.execute_batch(sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 23).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        // Two albums of 3 single-sided pages; album 1 has two designs (page 1 uses the first),
        // album 2 one.
        for (id, guid) in [(1, "a"), (2, "b")] {
            conn.execute(
                "INSERT INTO album_settings (id, guid, collection_id, name, created_at, page_count, double_sided) VALUES (?1, ?2, 1, 'A', '2026-01-01', 3, 0)",
                rusqlite::params![id, guid],
            )
            .unwrap();
        }
        for (id, album) in [(10, 1), (11, 2), (12, 1)] {
            conn.execute(
                "INSERT INTO album_designs (id, guid, album_id, kind, created_at) VALUES (?1, ?2, ?3, 'page', '2026-01-01')",
                rusqlite::params![id, format!("d{id}"), album],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO album_spread_designs (album_id, first_page, design_id) VALUES (1, 1, 10)", []).unwrap();

        apply(&mut conn).unwrap();
        let names: Vec<(i64, String, bool)> = conn
            .prepare("SELECT id, name, is_default FROM album_designs ORDER BY id")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(names, [(10, "Design 1".to_string(), false), (11, "Design 1".to_string(), false), (12, "Design 2".to_string(), false)]);

        // What `ProjectDb::open` then does for every album: the defaults, and blank pages filled.
        for album in crate::db::albums::list_albums(&conn).unwrap() {
            crate::db::designs::ensure_defaults(&conn, &album).unwrap();
        }
        let designs = crate::db::designs::list_designs(&conn, 1).unwrap();
        assert_eq!(designs[0].name, "Default Page");
        assert!(designs[0].is_default);
        let default = designs[0].id;
        assert_eq!(crate::db::designs::spread_designs(&conn, 1).unwrap(), [(1, 10), (2, default), (3, default)]);
        // Migration 0025: existing albums keep drawing borderless, square-cornered areas.
        let album = crate::db::albums::get_album(&conn, 1).unwrap().unwrap();
        assert_eq!((album.default_border_width_mm, album.default_corner_radius_mm), (0.0, 0.0));
    }

    /// Migration 0029: a database that still has the (removed) Events tables, with rows in
    /// them, loses both tables on upgrade.
    #[test]
    fn upgrading_drops_the_events_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations_through_0009().to_latest(&mut conn).unwrap();
        conn.execute("INSERT INTO images (key, path, image_type) VALUES ('a', 'a.jpg', 'jpg')", []).unwrap();
        conn.execute("INSERT INTO events (id, event_type, notes, title) VALUES (1, 'Session', '', '1')", []).unwrap();
        conn.execute("INSERT INTO event_images (event_id, image_key) VALUES (1, 'a')", []).unwrap();

        apply(&mut conn).unwrap();

        let remaining: i64 = conn
            .query_row("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('events', 'event_images')", [], |r| r.get(0))
            .unwrap();
        assert_eq!(remaining, 0);
        let images: i64 = conn.query_row("SELECT COUNT(*) FROM images", [], |r| r.get(0)).unwrap();
        assert_eq!(images, 1);
    }

    #[test]
    fn upgrading_gives_existing_text_areas_no_background_and_no_margin() {
        let mut conn = Connection::open_in_memory().unwrap();
        migrations().to_version(&mut conn, 29).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        conn.execute(
            "INSERT INTO album_text_areas (guid, album_id, first_page, center_x_mm, center_y_mm, width_mm, height_mm, \
             rotation_deg, layer, text, font_face, font_size_pt, created_at) \
             VALUES ('t', 1, 1, 10, 10, 20, 10, 0, 1, 'Hi', 'Segoe UI', 12, '2026-01-01')",
            [],
        )
        .unwrap();

        apply(&mut conn).unwrap();

        let (color, alpha, margin): (u32, u8, f64) = conn
            .query_row("SELECT background_color, background_alpha, margin_mm FROM album_text_areas", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((color, alpha, margin), (0xFFFFFF, 0, 0.0));
    }
}
