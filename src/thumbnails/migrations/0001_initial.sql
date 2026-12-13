-- One stored thumbnail per photo (image key), made by Edit > Generate Thumbnails or on demand.
-- source_size/source_modified identify the file version it was made from (keys are path hashes,
-- so a changed file is only noticed by these). jpeg is NULL for a photo that couldn't be decoded,
-- so it isn't retried until the file changes.
CREATE TABLE thumbnails (
    image_key       TEXT PRIMARY KEY,
    source_size     INTEGER NOT NULL,
    source_modified INTEGER NOT NULL,
    width           INTEGER NOT NULL,
    height          INTEGER NOT NULL,
    jpeg            BLOB,
    created_at      TEXT NOT NULL
);
