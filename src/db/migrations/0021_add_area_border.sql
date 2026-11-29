ALTER TABLE album_design_areas ADD COLUMN border_width_mm REAL NOT NULL DEFAULT 0;
-- 0xRRGGBB; 0 is black.
ALTER TABLE album_design_areas ADD COLUMN border_color INTEGER NOT NULL DEFAULT 0;
