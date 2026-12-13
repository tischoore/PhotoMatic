-- When each camera (top-level) directory's thumbnails were last brought up to date, and how many
-- of its photos that covered. Written when Generate/Update Thumbnails finishes a directory.
CREATE TABLE thumbnail_directories (
    toplevel_dir TEXT PRIMARY KEY,
    generated_at TEXT NOT NULL,
    photo_count  INTEGER NOT NULL
);
