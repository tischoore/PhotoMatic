-- The user's own paper sizes (Edit > Paper Sizes...), listed after the built-in ones. Portrait:
-- width_mm <= height_mm. key is what an album's paper_size stores: 'custom:' and a GUID.
CREATE TABLE paper_sizes (
    key        TEXT PRIMARY KEY,
    name       TEXT NOT NULL UNIQUE COLLATE NOCASE,
    width_mm   REAL NOT NULL,
    height_mm  REAL NOT NULL,
    created_at TEXT NOT NULL
);
