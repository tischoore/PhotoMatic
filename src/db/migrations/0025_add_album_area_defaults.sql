-- The album's default border width and corner radius (mm) for newly drawn photo areas; locked
-- with the other settings by the padlock. 0 keeps the old behaviour: no border, square corners.
ALTER TABLE album_settings ADD COLUMN default_border_width_mm REAL NOT NULL DEFAULT 0;
ALTER TABLE album_settings ADD COLUMN default_corner_radius_mm REAL NOT NULL DEFAULT 0;
