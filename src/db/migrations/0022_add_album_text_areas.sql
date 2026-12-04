CREATE TABLE album_text_areas (
    id           INTEGER PRIMARY KEY,
    guid         TEXT NOT NULL UNIQUE,
    album_id     INTEGER NOT NULL REFERENCES album_settings(id),
    -- The page/spread it sits on; the geometry is in that page/spread's design coordinates.
    first_page   INTEGER NOT NULL,
    center_x_mm  REAL NOT NULL,
    center_y_mm  REAL NOT NULL,
    width_mm     REAL NOT NULL,
    height_mm    REAL NOT NULL,
    rotation_deg REAL NOT NULL DEFAULT 0,
    layer        INTEGER NOT NULL,
    text         TEXT NOT NULL DEFAULT '',
    font_face    TEXT NOT NULL DEFAULT 'Segoe UI',
    font_size_pt REAL NOT NULL DEFAULT 12,
    bold         INTEGER NOT NULL DEFAULT 0,
    italic       INTEGER NOT NULL DEFAULT 0,
    underline    INTEGER NOT NULL DEFAULT 0,
    -- 0xRRGGBB; 0 is black.
    color        INTEGER NOT NULL DEFAULT 0,
    -- left | center | right
    align        TEXT NOT NULL DEFAULT 'left',
    created_at   TEXT NOT NULL
);
CREATE INDEX idx_album_text_areas_album ON album_text_areas(album_id, first_page);
