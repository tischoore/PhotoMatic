CREATE TABLE album_area_photos (
    album_id   INTEGER NOT NULL REFERENCES album_settings(id),
    first_page INTEGER NOT NULL,
    area_id    INTEGER NOT NULL REFERENCES album_design_areas(id),
    image_key  TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (album_id, first_page, area_id)
);
CREATE INDEX idx_album_area_photos_area_id ON album_area_photos(area_id);
