mod albums;
mod collections;
mod designs;
mod directories;
mod events;
mod images;
mod migrations;
pub mod models;
mod project_settings;
mod text_areas;
mod time_links;

pub use albums::new_guid;
pub use collections::DEFAULT_COLLECTION_DESCRIPTION;
pub use events::{EventThresholds, MergePlan};

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;

use chrono::{Duration, NaiveDate, Utc};
use rusqlite::Connection;

use crate::exif;
use crate::scan;

pub struct ProjectDb {
    conn: Connection,
}

/// The schema version that added default designs (migration 0024).
const DEFAULT_DESIGNS_SCHEMA: i64 = 24;

/// The schema version from which every album keeps its own copy of its paper (migration 0027).
const PAPER_COPIES_SCHEMA: i64 = 27;

#[derive(Debug)]
pub enum DbError {
    Sqlite(rusqlite::Error),
    Migration(rusqlite_migration::Error),
    /// A change the data rules don't allow (e.g. deleting a default design).
    Refused(&'static str),
    /// A file-system step around the database (e.g. creating its folder).
    Io(std::io::Error),
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DbError::Sqlite(err) => write!(f, "{err}"),
            DbError::Migration(err) => write!(f, "{err}"),
            DbError::Refused(reason) => write!(f, "{reason}"),
            DbError::Io(err) => write!(f, "{err}"),
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(err: rusqlite::Error) -> Self {
        DbError::Sqlite(err)
    }
}

impl From<std::io::Error> for DbError {
    fn from(err: std::io::Error) -> Self {
        DbError::Io(err)
    }
}

impl From<rusqlite_migration::Error> for DbError {
    fn from(err: rusqlite_migration::Error) -> Self {
        DbError::Migration(err)
    }
}

impl ProjectDb {
    /// Opens (creating if needed) the SQLite database at `path` and migrates it to the
    /// latest schema version.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let mut conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA foreign_keys = ON")?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        migrations::apply(&mut conn)?;
        // Albums from before default designs (schema 24) get theirs, and their pages/spreads
        // without a design get the default, once, on the upgrade. Albums made since get them
        // when created and keep them up to date (`designs::ensure_defaults`).
        if version < DEFAULT_DESIGNS_SCHEMA {
            for album in albums::list_albums(&conn)? {
                designs::ensure_defaults(&conn, &album)?;
            }
        }
        // Albums from before paper copies get one, once, on the upgrade.
        if version < PAPER_COPIES_SCHEMA {
            albums::fill_in_paper_copies(&conn)?;
        }
        Ok(ProjectDb { conn })
    }

    pub fn schema_version(&self) -> Result<i64, DbError> {
        self.conn.query_row("PRAGMA user_version", [], |row| row.get(0)).map_err(DbError::Sqlite)
    }

    /// Folds one discovered `ScanUnit` into the database as the scan walks the
    /// filesystem, so `images`/`directories` rows land while the scan is still
    /// running rather than only once the whole tree has been walked. For a
    /// top-level directory, its `directories` row is upserted before its images,
    /// so the images' `toplevel_dir` foreign key always has a target to point to.
    pub fn apply_scan_unit(&mut self, unit: &scan::ScanUnit) -> Result<(), DbError> {
        match unit {
            scan::ScanUnit::RootFiles(files) => {
                let images = to_image_records(files, None);
                images::upsert_images(&mut self.conn, &images)?;
            }
            scan::ScanUnit::ToplevelDir { name, files } => {
                directories::upsert_directories(&mut self.conn, std::slice::from_ref(name))?;
                let images = to_image_records(files, Some(name.clone()));
                images::upsert_images(&mut self.conn, &images)?;
            }
        }
        Ok(())
    }

    /// Called once after every `ScanUnit` from a scan has been applied: stamps
    /// `project_settings.last_scan`, then re-derives RAW/compressed links from scratch —
    /// relinking everything when `link_raw_images` is enabled, or clearing every link when
    /// it's disabled — and keeps collection membership in step with that: a linked RAW is
    /// removed from every collection it's in (`remove_linked_raw_images_from_collections`),
    /// or every image is restored to the default collection
    /// (`restore_all_images_to_default_collection`). Unconditional either way (not skipped
    /// when disabled), so the database's link state — and now collection membership — always
    /// matches the current project setting regardless of history.
    pub fn finish_scan(&mut self, link_raw_images: bool) -> Result<(), DbError> {
        project_settings::update_last_scan(&self.conn, Utc::now())?;
        if link_raw_images {
            images::relink_raw_images(&mut self.conn)?;
            collections::remove_linked_raw_images_from_collections(&self.conn)
        } else {
            images::clear_raw_links(&self.conn)?;
            collections::restore_all_images_to_default_collection(&self.conn)
        }
    }

    /// Recomputes every RAW/compressed link immediately — used when the "Link RAW and
    /// compressed images" checkbox transitions from unchecked to checked for an
    /// already-scanned project, so it doesn't need a rescan to take effect.
    pub fn relink_raw_images(&mut self) -> Result<(), DbError> {
        images::relink_raw_images(&mut self.conn)
    }

    /// Clears every RAW/compressed link immediately — used when "Link RAW and compressed
    /// images" is unchecked.
    pub fn clear_raw_links(&self) -> Result<(), DbError> {
        images::clear_raw_links(&self.conn)
    }

    /// Removes every RAW image that currently has a linked compressed counterpart from every
    /// collection it belongs to — used immediately when the "Link RAW and compressed images"
    /// checkbox is checked for an already-scanned project (see `finish_scan` for the
    /// always-in-sync version applied on every scan).
    pub fn remove_linked_raw_images_from_collections(&self) -> Result<(), DbError> {
        collections::remove_linked_raw_images_from_collections(&self.conn)
    }

    /// Re-adds every image (RAW included) to the default collection — used immediately when
    /// "Link RAW and compressed images" is unchecked for an already-scanned project.
    pub fn restore_all_images_to_default_collection(&self) -> Result<(), DbError> {
        collections::restore_all_images_to_default_collection(&self.conn)
    }

    /// The event-eligible image list (excludes a RAW image currently linked to a compressed
    /// sibling) — backs Generate Events instead of `list_images` when RAW linking is in play.
    pub fn list_images_for_event_generation(&self) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_event_eligible_images(&self.conn)
    }

    /// Set Time Correction's photos: the event-eligible ones that haven't been deleted (see
    /// `images::list_time_correction_images`).
    pub fn list_images_for_time_correction(&self) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_time_correction_images(&self.conn)
    }

    /// Batched lookup by key — used by the Image Viewer to fetch every displayed photo's
    /// linked counterpart in one query.
    pub fn list_images_by_keys(&self, keys: &[String]) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_images_by_keys(&self.conn, keys)
    }

    // The methods below have no GUI caller yet — this phase is backend/schema
    // plumbing only (see add_db.md). They're built now so a later metadata-editing UI
    // phase only adds controls + wiring, not schema/DB code.
    pub fn project_settings(&self) -> Result<models::ProjectSettings, DbError> {
        project_settings::get(&self.conn)
    }

    #[allow(dead_code)]
    pub fn update_project_settings(
        &self,
        name: &str,
        date_begin: Option<NaiveDate>,
        date_end: Option<NaiveDate>,
        author: &str,
    ) -> Result<(), DbError> {
        project_settings::update(&self.conn, name, date_begin, date_end, author)
    }

    #[allow(dead_code)]
    pub fn list_directories(&self) -> Result<Vec<models::DirectoryRecord>, DbError> {
        directories::list_directories(&self.conn)
    }

    #[allow(dead_code)]
    pub fn update_directory_metadata(&self, dir_name: &str, author: &str, camera_type: &str) -> Result<(), DbError> {
        directories::update_directory_metadata(&self.conn, dir_name, author, camera_type)
    }

    #[allow(dead_code)]
    pub fn list_images(&self) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_images(&self.conn)
    }

    /// Images that have never had EXIF metadata extraction attempted — the work
    /// list Generate MetaData iterates.
    pub fn list_images_pending_metadata(&self) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_images_pending_metadata(&self.conn)
    }

    /// Writes extracted EXIF metadata for the image `key`, stamping `metadata_read_at`
    /// so it drops out of `list_images_pending_metadata` regardless of outcome.
    pub fn update_image_metadata(&self, key: &str, metadata: &exif::ImageMetadata) -> Result<(), DbError> {
        images::update_metadata(&self.conn, key, metadata)
    }

    /// Sets every photo's `corrected_date_taken` to its `date_taken` plus its camera's correction
    /// (`None`: no correction) — Set Time Correction's OK, and reapplying after Generate MetaData.
    pub fn set_time_corrections(&mut self, corrections: &[(Option<String>, Option<Duration>)]) -> Result<(), DbError> {
        images::set_time_corrections(&mut self.conn, corrections)
    }

    /// Recalculates every photo's corrected time from the stored camera links and master: each
    /// camera's `date_taken` plus its correction along the links from the master
    /// (`time_correction::camera_offsets`), its own clock when no link reaches it. The master is
    /// the chosen one, else the camera with the most (undeleted, event-eligible) photos.
    pub fn apply_camera_links(&mut self) -> Result<(), DbError> {
        use crate::time_correction::{camera_offsets, effective_master, group_lanes, Camera};
        let links = self.camera_links()?;
        let chosen = self.time_master()?;
        let counts: Vec<(Camera, usize)> =
            group_lanes(self.list_images_for_time_correction()?).into_iter().map(|lane| (lane.toplevel_dir, lane.photos.len())).collect();
        let mut cameras: Vec<Camera> = self.list_images()?.into_iter().map(|image| image.toplevel_dir).collect();
        cameras.sort();
        cameras.dedup();
        let corrections = match effective_master(chosen.as_ref(), &counts) {
            Some(master) => camera_offsets(&master, &cameras, &links),
            None => cameras.into_iter().map(|camera| (camera, None)).collect(),
        };
        self.set_time_corrections(&corrections)
    }

    /// Set Time Correction's camera links.
    pub fn camera_links(&self) -> Result<Vec<crate::time_correction::CameraLink>, DbError> {
        time_links::list_links(&self.conn)
    }

    pub fn replace_camera_links(&self, links: &[crate::time_correction::CameraLink]) -> Result<(), DbError> {
        time_links::replace_links(&self.conn, links)
    }

    /// The chosen master camera, `None` when none has been chosen.
    pub fn time_master(&self) -> Result<Option<crate::time_correction::Camera>, DbError> {
        time_links::master(&self.conn)
    }

    pub fn set_time_master(&self, master: Option<&crate::time_correction::Camera>) -> Result<(), DbError> {
        time_links::set_master(&self.conn, master)
    }

    /// Per-directory, per-extension image counts backing the Left Navigation tree.
    pub fn directory_type_counts(&self) -> Result<Vec<(Option<String>, String, i64)>, DbError> {
        images::count_by_directory_and_type(&self.conn)
    }

    /// Images under a top-level directory, optionally filtered to one File Type, for the
    /// Context Window's "Image List" tabs.
    pub fn list_images_by_directory(
        &self,
        toplevel_dir: &str,
        image_type: Option<&str>,
    ) -> Result<Vec<models::ImageRecord>, DbError> {
        images::list_images_by_directory(&self.conn, toplevel_dir, image_type)
    }

    /// Diffs a fresh clustering of `images` at all three tiers (Tight Burst, Session,
    /// Multi-hour) against the events already in the database, without writing anything yet —
    /// backs the "Generate Events" button. Pass the result to `apply_event_regeneration` once
    /// any destructive part of it (`MergePlan.discarded_edited_titles`) has been confirmed.
    pub fn plan_event_regeneration(
        &self,
        images: &[models::ImageRecord],
        thresholds: &EventThresholds,
    ) -> Result<MergePlan, DbError> {
        events::plan_regeneration(&self.conn, images, thresholds)
    }

    /// Writes a previously computed `MergePlan` to the `events`/`event_images` tables.
    pub fn apply_event_regeneration(&mut self, plan: MergePlan) -> Result<(), DbError> {
        events::apply_plan(&mut self.conn, plan)
    }

    /// Every generated event with its photo count, chronologically ordered — backs the
    /// Left Navigation tree's Events node.
    pub fn list_events(&self) -> Result<Vec<models::EventSummary>, DbError> {
        events::list_events(&self.conn)
    }

    /// The photos belonging to one event, chronologically ordered — an event tab's photo table.
    pub fn event_images(&self, event_id: i64) -> Result<Vec<models::ImageRecord>, DbError> {
        events::event_images(&self.conn, event_id)
    }

    /// One event's id/type/title/notes, for populating a newly opened event tab.
    pub fn get_event(&self, event_id: i64) -> Result<Option<models::EventRecord>, DbError> {
        events::get_event(&self.conn, event_id)
    }

    /// Writes a user-edited title/notes back to one event.
    pub fn update_event(&self, event_id: i64, title: &str, notes: &str) -> Result<(), DbError> {
        events::update_event(&self.conn, event_id, title, notes)
    }

    /// Ensures the project's default collection exists (named `name`) and links every
    /// current image into it — backs the Generate MetaData / Update MetaData button.
    pub fn sync_default_collection(&mut self, name: &str, description: &str) -> Result<i64, DbError> {
        collections::sync_default_collection(&mut self.conn, name, description)
    }

    /// Whether the default collection has ever been created — backs the Generate/Update
    /// MetaData button's label.
    pub fn default_collection_exists(&self) -> Result<bool, DbError> {
        collections::default_collection_exists(&self.conn)
    }

    /// Creates a new, user-defined collection — backs the "Add Collection..." dialog's
    /// Accept. Returns its new id.
    pub fn create_collection(&self, name: &str, description: &str, shortcut: &str) -> Result<i64, DbError> {
        collections::create_collection(&self.conn, name, description, shortcut)
    }

    /// Overwrites an existing collection's name/description/shortcut — backs the "Edit
    /// Collection..." dialog's Accept.
    pub fn update_collection(&self, id: i64, name: &str, description: &str, shortcut: &str) -> Result<(), DbError> {
        collections::update_collection(&self.conn, id, name, description, shortcut)
    }

    /// Deletes a collection, every `collection_images` row that referenced it and every
    /// album made from it — backs the Left Navigation tree's Delete context menu item.
    pub fn delete_collection(&mut self, id: i64) -> Result<(), DbError> {
        collections::delete_collection(&mut self.conn, id)
    }

    /// Creates an album for `collection_id` with default settings and a new GUID — backs the
    /// collection context menu's Create Album. Returns its new id.
    /// The album starts with its default designs, page 1 using Default Page.
    pub fn create_album(&self, collection_id: i64, name: &str) -> Result<i64, DbError> {
        let id = albums::create_album(&self.conn, collection_id, name)?;
        if let Some(album) = albums::get_album(&self.conn, id)? {
            designs::ensure_defaults(&self.conn, &album)?;
        }
        Ok(id)
    }

    /// A single album by id.
    pub fn get_album(&self, id: i64) -> Result<Option<models::AlbumRecord>, DbError> {
        albums::get_album(&self.conn, id)
    }

    /// Every album, ordered by id ascending — backs the Library tree's Albums node.
    pub fn list_albums(&self) -> Result<Vec<models::AlbumRecord>, DbError> {
        albums::list_albums(&self.conn)
    }

    /// Every album made from `collection_id` — counted in the collection Delete confirmation.
    pub fn list_albums_for_collection(&self, collection_id: i64) -> Result<Vec<models::AlbumRecord>, DbError> {
        albums::list_albums_for_collection(&self.conn, collection_id)
    }

    /// Saves an album's editable settings — backs the Album window's Properties pane.
    pub fn update_album(&self, album: &models::AlbumRecord) -> Result<(), DbError> {
        albums::update_album(&self.conn, album)
    }

    /// The Pages overview's Apply and Insert Page: see `albums::rearrange_pages`.
    pub fn rearrange_pages(&self, album: &models::AlbumRecord, moves: &[(i64, i64)], new_designs: &[(i64, i64)]) -> Result<(), DbError> {
        albums::rearrange_pages(&self.conn, album, moves, new_designs)
    }

    /// Remove Page: see `albums::remove_pages`.
    pub fn remove_pages(&self, album: &models::AlbumRecord, removed: (i64, i64)) -> Result<(), DbError> {
        albums::remove_pages(&self.conn, album, removed)
    }

    /// Deletes one album — backs the Albums tree node's Delete context menu item.
    pub fn delete_album(&self, id: i64) -> Result<(), DbError> {
        albums::delete_album(&self.conn, id)
    }

    /// Creates an empty design of `kind` (`"page"`/`"spread"`) in an album, named the next
    /// "Design N". Returns its id.
    pub fn create_design(&self, album_id: i64, kind: &str) -> Result<i64, DbError> {
        designs::create_design(&self.conn, album_id, kind)
    }

    /// Every design of an album — the Album window's Designs strip.
    pub fn list_designs(&self, album_id: i64) -> Result<Vec<models::DesignRecord>, DbError> {
        designs::list_designs(&self.conn, album_id)
    }

    /// Deletes a design with its areas and selections — the strip's Delete Design. A default
    /// design is refused.
    pub fn delete_design(&self, design_id: i64) -> Result<(), DbError> {
        designs::delete_design(&self.conn, design_id)
    }

    /// Renames a design — the strip's Rename.
    /// Adds a design with copied photo areas (`designs::create_design_with_areas`).
    pub fn create_design_with_areas(&self, album_id: i64, kind: &str, name: &str, areas: &[models::DesignAreaRecord]) -> Result<i64, DbError> {
        designs::create_design_with_areas(&self.conn, album_id, kind, name, areas)
    }

    pub fn rename_design(&self, design_id: i64, name: &str) -> Result<(), DbError> {
        designs::rename_design(&self.conn, design_id, name)
    }

    /// Creates `album`'s missing default designs and gives every page/spread without a fitting
    /// design its default — see `designs::ensure_defaults`.
    pub fn ensure_default_designs(&self, album: &models::AlbumRecord) -> Result<(), DbError> {
        designs::ensure_defaults(&self.conn, album)
    }

    /// Every photo area of a design.
    pub fn list_design_areas(&self, design_id: i64) -> Result<Vec<models::DesignAreaRecord>, DbError> {
        designs::list_design_areas(&self.conn, design_id)
    }

    /// Every photo area of every design of an album.
    pub fn list_album_areas(&self, album_id: i64) -> Result<Vec<models::DesignAreaRecord>, DbError> {
        designs::list_album_areas(&self.conn, album_id)
    }

    /// Adds a photo area (a new id and GUID are assigned). Returns its id.
    pub fn create_area(&self, area: &models::DesignAreaRecord) -> Result<i64, DbError> {
        designs::create_area(&self.conn, area)
    }

    /// Saves one photo area's geometry, layer and letter order.
    pub fn update_area(&self, area: &models::DesignAreaRecord) -> Result<(), DbError> {
        designs::update_area(&self.conn, area)
    }

    /// Saves several photo areas in one transaction.
    pub fn update_areas(&self, areas: &[models::DesignAreaRecord]) -> Result<(), DbError> {
        designs::update_areas(&self.conn, areas)
    }

    /// Deletes one photo area.
    pub fn delete_area(&self, id: i64) -> Result<(), DbError> {
        designs::delete_area(&self.conn, id)
    }

    /// Every page/spread selection of an album as `(first_page, design_id)`.
    pub fn spread_designs(&self, album_id: i64) -> Result<Vec<(i64, i64)>, DbError> {
        designs::spread_designs(&self.conn, album_id)
    }

    /// Makes the page/spread starting at `first_page` use `design_id`.
    pub fn select_design(&self, album_id: i64, first_page: i64, design_id: i64) -> Result<(), DbError> {
        designs::select_design(&self.conn, album_id, first_page, design_id)
    }

    /// Removes the selections of the pages/spreads starting at `first_pages`.
    pub fn clear_selections(&self, album_id: i64, first_pages: &[i64]) -> Result<(), DbError> {
        designs::clear_selections(&self.conn, album_id, first_pages)
    }

    pub fn place_photo(&self, album_id: i64, first_page: i64, area_id: i64, image_key: &str) -> Result<(), DbError> {
        designs::place_photo(&self.conn, album_id, first_page, area_id, image_key)
    }

    pub fn remove_photo(&self, album_id: i64, first_page: i64, area_id: i64) -> Result<(), DbError> {
        designs::remove_photo(&self.conn, album_id, first_page, area_id)
    }

    pub fn set_photo_crop(&self, album_id: i64, first_page: i64, area_id: i64, zoom: f64, x: f64, y: f64) -> Result<(), DbError> {
        designs::set_photo_crop(&self.conn, album_id, first_page, area_id, zoom, x, y)
    }

    pub fn area_photos(&self, album_id: i64) -> Result<Vec<models::AreaPhotoRecord>, DbError> {
        designs::area_photos(&self.conn, album_id)
    }

    pub fn create_text_area(&self, area: &models::TextAreaRecord) -> Result<i64, DbError> {
        text_areas::create_text_area(&self.conn, area)
    }

    pub fn list_text_areas(&self, album_id: i64) -> Result<Vec<models::TextAreaRecord>, DbError> {
        text_areas::list_text_areas(&self.conn, album_id)
    }

    pub fn update_text_area(&self, area: &models::TextAreaRecord) -> Result<(), DbError> {
        text_areas::update_text_area(&self.conn, area)
    }

    pub fn update_text_areas(&self, areas: &[models::TextAreaRecord]) -> Result<(), DbError> {
        text_areas::update_text_areas(&self.conn, areas)
    }

    pub fn delete_text_area(&self, id: i64) -> Result<(), DbError> {
        text_areas::delete_text_area(&self.conn, id)
    }

    /// Every collection, ordered by id ascending — backs the Left Navigation tree's
    /// Collections node and the Image Viewer's per-collection toggle buttons.
    pub fn list_collections(&self) -> Result<Vec<models::CollectionRecord>, DbError> {
        collections::list_collections(&self.conn)
    }

    /// A single collection by id, for prefilling the "Edit Collection..." dialog.
    pub fn get_collection(&self, id: i64) -> Result<Option<models::CollectionRecord>, DbError> {
        collections::get_collection(&self.conn, id)
    }

    /// Records which photo the Image Viewer should resume on for this collection —
    /// `None` when it's the collection's first photo. Called on every navigation while a
    /// collection-scoped Image Viewer session is open.
    pub fn set_collection_current_image(&self, collection_id: i64, image_key: Option<&str>) -> Result<(), DbError> {
        collections::set_current_image(&self.conn, collection_id, image_key)
    }

    /// The id of the default collection (structurally, the lowest-id `collections` row) —
    /// lets the GUI grey out Delete for it.
    pub fn default_collection_id(&self) -> Result<Option<i64>, DbError> {
        collections::default_collection_id(&self.conn)
    }

    /// The photos belonging to one collection, chronologically ordered — backs the
    /// collection's View context menu item.
    pub fn collection_images(&self, collection_id: i64) -> Result<Vec<models::ImageRecord>, DbError> {
        collections::collection_images(&self.conn, collection_id)
    }

    /// How many photos belong to a collection — backs the "inactive if empty" rule on the
    /// View context menu item.
    pub fn collection_image_count(&self, collection_id: i64) -> Result<i64, DbError> {
        collections::collection_image_count(&self.conn, collection_id)
    }

    /// Every collection each of `keys` currently belongs to, batched into one query —
    /// preloads the Image Viewer's per-collection toggle button state.
    pub fn collections_for_images(&self, keys: &[String]) -> Result<HashMap<String, HashSet<i64>>, DbError> {
        collections::collections_for_images(&self.conn, keys)
    }

    /// Adds one image to a collection — an Image Viewer toggle button turning on.
    pub fn add_image_to_collection(&self, collection_id: i64, image_key: &str) -> Result<(), DbError> {
        collections::add_image_to_collection(&self.conn, collection_id, image_key)
    }

    /// Removes one image from a collection — an Image Viewer toggle button turning off.
    pub fn remove_image_from_collection(&self, collection_id: i64, image_key: &str) -> Result<(), DbError> {
        collections::remove_image_from_collection(&self.conn, collection_id, image_key)
    }

    /// Writes one image's rotation (degrees clockwise) — the Image Viewer's Rotate button
    /// (Alt+R).
    pub fn set_image_rotation(&self, key: &str, rotation: i32) -> Result<(), DbError> {
        images::set_rotation(&self.conn, key, rotation)
    }

    /// Writes one image's Simplest Color Balance correction — the Image Viewer's Auto Correct
    /// checkbox being checked.
    pub fn set_image_color_correction(
        &self,
        key: &str,
        params: &crate::color_correction::ColorCorrectionParams,
    ) -> Result<(), DbError> {
        images::set_color_correction(&self.conn, key, params)
    }

    /// Deletes one image's Simplest Color Balance correction (including its blend fraction) —
    /// the Image Viewer's Auto Correct checkbox being unchecked.
    pub fn clear_image_color_correction(&self, key: &str) -> Result<(), DbError> {
        images::clear_color_correction(&self.conn, key)
    }

    /// Writes one image's Auto Correct blend fraction — the Image Viewer's Blend slider. A
    /// lighter-weight write than `set_image_color_correction`: the clip points aren't changing.
    pub fn set_image_color_blend(&self, key: &str, blend: f64) -> Result<(), DbError> {
        images::set_color_blend(&self.conn, key, blend)
    }

    /// Resets one image's `corrected_date_taken` back to its original `date_taken` — the Image
    /// Viewer's Edit > Clear Time Correction.
    pub fn clear_image_time_correction(&self, key: &str) -> Result<(), DbError> {
        images::clear_time_correction(&self.conn, key)
    }

    /// Resets every image's `corrected_date_taken` back to its original `date_taken` and forgets
    /// Set Time Correction's camera links and master — Clear All Time Correction.
    pub fn clear_all_time_corrections(&self) -> Result<(), DbError> {
        images::clear_all_time_corrections(&self.conn)?;
        time_links::replace_links(&self.conn, &[])?;
        time_links::set_master(&self.conn, None)
    }

    /// Removes one image from every collection it belongs to, default collection included —
    /// backs the Image Viewer's Delete button.
    pub fn remove_image_from_all_collections(&self, image_key: &str) -> Result<(), DbError> {
        collections::remove_image_from_all_collections(&self.conn, image_key)
    }

    /// Removes one image from every event it belongs to — backs the Image Viewer's Delete button.
    pub fn remove_image_from_all_events(&self, image_key: &str) -> Result<(), DbError> {
        events::remove_image_from_all_events(&self.conn, image_key)
    }
}

/// Normalizes a relative path to forward-slash (POSIX) separators, regardless of the
/// platform's native separator, so stored paths are portable across machines.
fn normalize_path(path: &Path) -> String {
    path.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")
}

/// Maps `ScannedFile`s to `ImageRecord`s: normalizes each path to POSIX separators,
/// hashes it into a stable image key, and stamps `toplevel_dir`.
fn to_image_records(files: &[scan::ScannedFile], toplevel_dir: Option<String>) -> Vec<models::ImageRecord> {
    files
        .iter()
        .map(|file| {
            let path = normalize_path(&file.relative_path);
            models::ImageRecord {
                key: images::image_key(&path),
                path,
                image_type: file.extension.clone(),
                toplevel_dir: toplevel_dir.clone(),
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan::{ScanUnit, ScannedFile};
    use std::path::PathBuf;

    fn temp_db_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("photomatic-test-db-{}-{}.sqlite3", std::process::id(), name))
    }

    /// Mirrors what `scan::scan_directory` would report for a root containing
    /// `a.jpg` directly, plus a `sub` directory containing `b.cr2`.
    fn sample_units() -> Vec<ScanUnit> {
        vec![
            ScanUnit::RootFiles(vec![ScannedFile {
                relative_path: PathBuf::from("a.jpg"),
                extension: "jpg".to_string(),
                toplevel_dir: None,
            }]),
            ScanUnit::ToplevelDir {
                name: "sub".to_string(),
                files: vec![ScannedFile {
                    relative_path: PathBuf::from("sub").join("b.cr2"),
                    extension: "cr2".to_string(),
                    toplevel_dir: Some("sub".to_string()),
                }],
            },
        ]
    }

    fn apply_units(db: &mut ProjectDb, units: &[ScanUnit]) {
        for unit in units {
            db.apply_scan_unit(unit).unwrap();
        }
    }

    #[test]
    fn open_on_nonexistent_path_creates_it_and_migrates_to_latest() {
        let path = temp_db_path("open-fresh");
        std::fs::remove_file(&path).ok();

        let db = ProjectDb::open(&path).unwrap();

        assert!(path.exists());
        assert_eq!(db.schema_version().unwrap(), 28);
    }

    #[test]
    fn a_new_album_starts_with_its_default_designs() {
        let path = temp_db_path("new_album_defaults");
        let db = ProjectDb::open(&path).unwrap();
        let collection = db.create_collection("Trip", "", "t").unwrap();
        let album = db.create_album(collection, "Trip Album").unwrap();
        let designs = db.list_designs(album).unwrap();
        // New albums are double-sided: Default Page and Default Spread, page 1 using the first.
        assert_eq!(designs.iter().map(|d| (d.name.as_str(), d.is_default)).collect::<Vec<_>>(), [("Default Page", true), ("Default Spread", true)]);
        assert_eq!(db.spread_designs(album).unwrap(), [(1, designs[0].id)]);
        drop(db);
        std::fs::remove_file(&path).ok();

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn reopening_an_already_migrated_db_is_a_noop() {
        let path = temp_db_path("reopen");
        std::fs::remove_file(&path).ok();

        let db1 = ProjectDb::open(&path).unwrap();
        let version1 = db1.schema_version().unwrap();
        drop(db1);

        let db2 = ProjectDb::open(&path).unwrap();
        assert_eq!(db2.schema_version().unwrap(), version1);

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn apply_scan_unit_inserts_images_and_directories() {
        let path = temp_db_path("apply-scan-insert");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());

        let images = db.list_images().unwrap();
        assert_eq!(images.len(), 2);
        assert!(images.iter().any(|i| i.path == "a.jpg" && i.image_type == "jpg" && i.toplevel_dir.is_none()));
        assert!(images.iter().any(|i| {
            i.path == "sub/b.cr2" && i.image_type == "cr2" && i.toplevel_dir == Some("sub".to_string())
        }));

        let dirs = db.list_directories().unwrap();
        assert_eq!(dirs.len(), 1);
        assert_eq!(dirs[0].dir_name, "sub");
        assert_eq!(dirs[0].author, "");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn apply_scan_unit_twice_with_identical_units_does_not_duplicate_rows() {
        let path = temp_db_path("apply-scan-twice");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        apply_units(&mut db, &sample_units());

        assert_eq!(db.list_images().unwrap().len(), 2);
        assert_eq!(db.list_directories().unwrap().len(), 1);

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn rescan_does_not_clobber_user_entered_directory_metadata() {
        let path = temp_db_path("rescan-preserves-metadata");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        db.update_directory_metadata("sub", "Jane", "Canon").unwrap();

        let mut second_units = sample_units();
        second_units.push(ScanUnit::ToplevelDir { name: "new_dir".to_string(), files: vec![] });
        apply_units(&mut db, &second_units);

        let dirs = db.list_directories().unwrap();
        let sub = dirs.iter().find(|d| d.dir_name == "sub").unwrap();
        assert_eq!(sub.author, "Jane");
        assert_eq!(sub.camera_type, "Canon");

        let new_dir = dirs.iter().find(|d| d.dir_name == "new_dir").unwrap();
        assert_eq!(new_dir.author, "");
        assert_eq!(new_dir.camera_type, "");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn finish_scan_updates_last_scan_timestamp_but_apply_scan_unit_alone_does_not() {
        let path = temp_db_path("finish-scan-last-scan");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        assert!(db.project_settings().unwrap().last_scan.is_none());
        apply_units(&mut db, &sample_units());
        assert!(db.project_settings().unwrap().last_scan.is_none());

        db.finish_scan(false).unwrap();
        assert!(db.project_settings().unwrap().last_scan.is_some());

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn finish_scan_relinks_when_enabled_and_clears_when_disabled() {
        let path = temp_db_path("finish-scan-raw-linking");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(
            &mut db,
            &[ScanUnit::ToplevelDir {
                name: "50D".to_string(),
                files: vec![
                    ScannedFile { relative_path: PathBuf::from("50D").join("a.cr2"), extension: "cr2".to_string(), toplevel_dir: Some("50D".to_string()) },
                    ScannedFile { relative_path: PathBuf::from("50D").join("a.jpg"), extension: "jpg".to_string(), toplevel_dir: Some("50D".to_string()) },
                ],
            }],
        );

        db.finish_scan(true).unwrap();
        let images = db.list_images().unwrap();
        assert!(images.iter().all(|i| i.linked_key.is_some()), "every image should be linked once enabled");

        db.finish_scan(false).unwrap();
        let images = db.list_images().unwrap();
        assert!(images.iter().all(|i| i.linked_key.is_none()), "every link should be cleared once disabled");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn finish_scan_keeps_the_default_collection_in_sync_with_raw_linking() {
        let path = temp_db_path("finish-scan-collection-sync");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(
            &mut db,
            &[ScanUnit::ToplevelDir {
                name: "50D".to_string(),
                files: vec![
                    ScannedFile { relative_path: PathBuf::from("50D").join("a.cr2"), extension: "cr2".to_string(), toplevel_dir: Some("50D".to_string()) },
                    ScannedFile { relative_path: PathBuf::from("50D").join("a.jpg"), extension: "jpg".to_string(), toplevel_dir: Some("50D".to_string()) },
                ],
            }],
        );
        db.finish_scan(false).unwrap();
        let default_id = db.sync_default_collection("MyTrip", DEFAULT_COLLECTION_DESCRIPTION).unwrap();
        assert_eq!(db.collection_images(default_id).unwrap().len(), 2, "both images start in the default collection");

        db.finish_scan(true).unwrap();
        let members = db.collection_images(default_id).unwrap();
        assert_eq!(members.len(), 1, "the linked RAW should be removed once linking is enabled");
        assert_eq!(members[0].image_type, "jpg");

        db.finish_scan(false).unwrap();
        assert_eq!(db.collection_images(default_id).unwrap().len(), 2, "every image should be restored once linking is disabled");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn directory_type_counts_groups_by_directory_and_extension() {
        let path = temp_db_path("directory-type-counts");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());

        let counts = db.directory_type_counts().unwrap();
        assert_eq!(counts.len(), 2);
        assert!(counts.contains(&(None, "jpg".to_string(), 1)));
        assert!(counts.contains(&(Some("sub".to_string()), "cr2".to_string(), 1)));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn list_images_by_directory_filters_by_directory_and_optional_type() {
        let path = temp_db_path("list-images-by-directory");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        let units = vec![
            ScanUnit::ToplevelDir {
                name: "50D".to_string(),
                files: vec![
                    ScannedFile {
                        relative_path: PathBuf::from("50D").join("a.jpg"),
                        extension: "jpg".to_string(),
                        toplevel_dir: Some("50D".to_string()),
                    },
                    ScannedFile {
                        relative_path: PathBuf::from("50D").join("b.jpg"),
                        extension: "jpg".to_string(),
                        toplevel_dir: Some("50D".to_string()),
                    },
                    ScannedFile {
                        relative_path: PathBuf::from("50D").join("c.cr2"),
                        extension: "cr2".to_string(),
                        toplevel_dir: Some("50D".to_string()),
                    },
                ],
            },
            ScanUnit::ToplevelDir {
                name: "other".to_string(),
                files: vec![ScannedFile {
                    relative_path: PathBuf::from("other").join("d.jpg"),
                    extension: "jpg".to_string(),
                    toplevel_dir: Some("other".to_string()),
                }],
            },
        ];
        apply_units(&mut db, &units);

        assert_eq!(db.list_images_by_directory("50D", None).unwrap().len(), 3);
        assert_eq!(
            db.list_images_by_directory("50D", Some("jpg"))
                .unwrap()
                .iter()
                .map(|i| i.path.as_str())
                .collect::<Vec<_>>(),
            vec!["50D/a.jpg", "50D/b.jpg"],
        );
        assert!(db.list_images_by_directory("nonexistent", None).unwrap().is_empty());

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn list_images_by_directory_orders_by_corrected_date_taken_rather_than_path() {
        let path = temp_db_path("list-images-by-directory-date-order");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(
            &mut db,
            &[ScanUnit::ToplevelDir {
                name: "50D".to_string(),
                files: vec![
                    ScannedFile { relative_path: PathBuf::from("50D").join("a.jpg"), extension: "jpg".to_string(), toplevel_dir: Some("50D".to_string()) },
                    ScannedFile { relative_path: PathBuf::from("50D").join("b.jpg"), extension: "jpg".to_string(), toplevel_dir: Some("50D".to_string()) },
                ],
            }],
        );
        // "a.jpg" sorts first by path, but is the more recent photo — the directory listing
        // should follow corrected_date_taken, not path.
        db.conn.execute("UPDATE images SET corrected_date_taken = '2026-01-02 00:00:00' WHERE path = '50D/a.jpg'", []).unwrap();
        db.conn.execute("UPDATE images SET corrected_date_taken = '2026-01-01 00:00:00' WHERE path = '50D/b.jpg'", []).unwrap();

        let paths: Vec<String> =
            db.list_images_by_directory("50D", None).unwrap().iter().map(|i| i.path.clone()).collect();

        assert_eq!(paths, vec!["50D/b.jpg".to_string(), "50D/a.jpg".to_string()]);

        std::fs::remove_file(&path).ok();
    }

    /// Mirrors `read_metadata`'s output for a fully-tagged JPEG.
    fn sample_metadata() -> exif::ImageMetadata {
        exif::ImageMetadata {
            date_taken: chrono::NaiveDate::from_ymd_opt(2024, 6, 15)
                .unwrap()
                .and_hms_opt(12, 30, 45),
            width: Some(800),
            height: Some(600),
            exposure_time_seconds: Some(1.0 / 500.0),
            iso: Some(200),
            focal_length_mm: Some(50.0),
            gps_latitude: Some(40.446_333),
            gps_longitude: Some(-79.982),
            gps_altitude_m: Some(123.4),
        }
    }

    #[test]
    fn list_images_pending_metadata_excludes_images_already_processed() {
        let path = temp_db_path("pending-metadata-selection");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        let key = images::image_key("a.jpg");
        db.update_image_metadata(&key, &sample_metadata()).unwrap();

        let pending = db.list_images_pending_metadata().unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].path, "sub/b.cr2");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn update_image_metadata_round_trips_through_list_images() {
        let path = temp_db_path("update-metadata-roundtrip");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        let key = images::image_key("a.jpg");
        let metadata = sample_metadata();
        db.update_image_metadata(&key, &metadata).unwrap();

        let images = db.list_images().unwrap();
        let image = images.iter().find(|i| i.path == "a.jpg").unwrap();
        assert_eq!(image.date_taken, metadata.date_taken);
        assert_eq!(image.corrected_date_taken, metadata.date_taken);
        assert_eq!(image.width, metadata.width);
        assert_eq!(image.height, metadata.height);
        assert_eq!(image.exposure_time, metadata.exposure_time_seconds);
        assert_eq!(image.iso, metadata.iso);
        assert_eq!(image.focal_length, metadata.focal_length_mm);
        assert_eq!(image.gps_latitude, metadata.gps_latitude);
        assert_eq!(image.gps_longitude, metadata.gps_longitude);
        assert_eq!(image.gps_altitude, metadata.gps_altitude_m);
        assert!(image.metadata_read_at.is_some());

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn rescan_does_not_clobber_or_requeue_already_generated_metadata() {
        let path = temp_db_path("rescan-preserves-metadata-generation");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        let key = images::image_key("a.jpg");
        db.update_image_metadata(&key, &sample_metadata()).unwrap();

        apply_units(&mut db, &sample_units());

        let images = db.list_images().unwrap();
        let image = images.iter().find(|i| i.path == "a.jpg").unwrap();
        assert_eq!(image.width, Some(800));
        assert!(image.metadata_read_at.is_some());

        let pending = db.list_images_pending_metadata().unwrap();
        assert!(!pending.iter().any(|i| i.path == "a.jpg"));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn metadata_reset_migration_requeues_already_processed_images_for_gps_backfill() {
        let path = temp_db_path("metadata-reset-migration-requeue");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        let key = images::image_key("a.jpg");
        db.update_image_metadata(&key, &sample_metadata()).unwrap();
        assert!(!db.list_images_pending_metadata().unwrap().iter().any(|i| i.path == "a.jpg"));

        // Simulates upgrading an already-migrated database: reapplying migration 0006's
        // effect must requeue every previously-processed image, so Generate MetaData can
        // pick up GPS for images that were scanned before GPS extraction existed.
        db.conn
            .execute_batch(include_str!("migrations/0006_reset_metadata_read_at_for_gps_backfill.sql"))
            .unwrap();

        let pending = db.list_images_pending_metadata().unwrap();
        assert!(pending.iter().any(|i| i.path == "a.jpg"));

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn project_settings_round_trips_through_update() {
        let path = temp_db_path("project-settings-roundtrip");
        std::fs::remove_file(&path).ok();
        let db = ProjectDb::open(&path).unwrap();

        let begin = chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let end = chrono::NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        db.update_project_settings("My Project", Some(begin), Some(end), "Alice").unwrap();

        let settings = db.project_settings().unwrap();
        assert_eq!(settings.project_name, "My Project");
        assert_eq!(settings.date_begin, Some(begin));
        assert_eq!(settings.date_end, Some(end));
        assert_eq!(settings.author, "Alice");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn sync_default_collection_round_trips_through_default_collection_exists() {
        let path = temp_db_path("sync-default-collection");
        std::fs::remove_file(&path).ok();
        let mut db = ProjectDb::open(&path).unwrap();

        apply_units(&mut db, &sample_units());
        assert!(!db.default_collection_exists().unwrap());

        db.sync_default_collection("MyTrip", DEFAULT_COLLECTION_DESCRIPTION).unwrap();
        assert!(db.default_collection_exists().unwrap());

        std::fs::remove_file(&path).ok();
    }
}
