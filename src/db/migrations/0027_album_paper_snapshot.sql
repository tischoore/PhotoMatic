-- Every album keeps its own copy of the paper it's on (name and portrait size), not only a
-- custom one: any paper size can now be deleted from the central database. Older albums on a
-- standard size get their copy filled in when the project opens (ProjectDb::open).
ALTER TABLE album_settings RENAME COLUMN custom_paper_name TO paper_name;
ALTER TABLE album_settings RENAME COLUMN custom_paper_width_mm TO paper_width_mm;
ALTER TABLE album_settings RENAME COLUMN custom_paper_height_mm TO paper_height_mm;
