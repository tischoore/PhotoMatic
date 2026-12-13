-- The design library: album designs saved for reuse in any project. An album gets its own copy
-- (`album_designs`), scaled from the page size the design was saved on (`page_*_mm`, one page —
-- a spread design spans two of them) to the album's; later library edits never touch albums.
CREATE TABLE design_library (
    id             INTEGER PRIMARY KEY,
    guid           TEXT NOT NULL UNIQUE,
    name           TEXT NOT NULL,
    -- page | spread
    kind           TEXT NOT NULL,
    page_width_mm  REAL NOT NULL,
    page_height_mm REAL NOT NULL,
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    UNIQUE (name, kind)
);

-- A library design's photo areas: the same geometry and style as `album_design_areas`.
CREATE TABLE design_library_areas (
    id               INTEGER PRIMARY KEY,
    design_id        INTEGER NOT NULL REFERENCES design_library(id) ON DELETE CASCADE,
    center_x_mm      REAL NOT NULL,
    center_y_mm      REAL NOT NULL,
    width_mm         REAL NOT NULL,
    height_mm        REAL NOT NULL,
    rotation_deg     REAL NOT NULL DEFAULT 0,
    layer            INTEGER NOT NULL,
    letter_order     INTEGER NOT NULL,
    corner_radius_mm REAL NOT NULL DEFAULT 0,
    border_width_mm  REAL NOT NULL DEFAULT 0,
    -- 0xRRGGBB; 0 is black.
    border_color     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX idx_design_library_areas_design_id ON design_library_areas(design_id);
