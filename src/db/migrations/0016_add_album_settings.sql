CREATE TABLE album_settings (
    id            INTEGER PRIMARY KEY,
    guid          TEXT NOT NULL UNIQUE,
    collection_id INTEGER NOT NULL REFERENCES collections(id),
    name          TEXT NOT NULL,
    paper_size    TEXT NOT NULL DEFAULT 'A4',
    orientation   TEXT NOT NULL DEFAULT 'portrait',
    margin_mm     REAL NOT NULL DEFAULT 10,
    page_count    INTEGER NOT NULL DEFAULT 1,
    page_limit    INTEGER,
    double_sided  INTEGER NOT NULL DEFAULT 1,
    current_page  INTEGER NOT NULL DEFAULT 1,
    created_at    TEXT NOT NULL
);
CREATE INDEX idx_album_settings_collection_id ON album_settings(collection_id);
