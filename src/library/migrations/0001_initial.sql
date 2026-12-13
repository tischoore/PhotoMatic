-- PhotoMatic's central library database (%APPDATA%\Tischer\PhotoMatic\photomatic.sqlite3):
-- what belongs to the user rather than to one project. Projects never reference it by id, so
-- a project folder stays self-contained.

-- App-wide preferences as key/value text (typed access in `library::LibraryDb`), so a new
-- preference needs no migration.
CREATE TABLE app_settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- File > Recent Projects, position 0 = newest.
CREATE TABLE recent_projects (
    position INTEGER PRIMARY KEY,
    path     TEXT NOT NULL UNIQUE COLLATE NOCASE
);
