CREATE TABLE album_designs (
    id         INTEGER PRIMARY KEY,
    guid       TEXT NOT NULL UNIQUE,
    album_id   INTEGER NOT NULL REFERENCES album_settings(id),
    kind       TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_album_designs_album_id ON album_designs(album_id);

CREATE TABLE album_design_areas (
    id           INTEGER PRIMARY KEY,
    guid         TEXT NOT NULL UNIQUE,
    design_id    INTEGER NOT NULL REFERENCES album_designs(id),
    center_x_mm  REAL NOT NULL,
    center_y_mm  REAL NOT NULL,
    width_mm     REAL NOT NULL,
    height_mm    REAL NOT NULL,
    rotation_deg REAL NOT NULL DEFAULT 0,
    layer        INTEGER NOT NULL,
    letter_order INTEGER NOT NULL,
    created_at   TEXT NOT NULL
);
CREATE INDEX idx_album_design_areas_design_id ON album_design_areas(design_id);

CREATE TABLE album_spread_designs (
    album_id   INTEGER NOT NULL REFERENCES album_settings(id),
    first_page INTEGER NOT NULL,
    design_id  INTEGER NOT NULL REFERENCES album_designs(id),
    PRIMARY KEY (album_id, first_page)
);
