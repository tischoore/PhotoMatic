-- 1 while the album's settings (paper, orientation, margin, pages, double-sided) are locked.
ALTER TABLE album_settings ADD COLUMN settings_locked INTEGER NOT NULL DEFAULT 0;
