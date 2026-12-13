-- An album on one of the user's own paper sizes (from the central library's paper_sizes) keeps
-- that paper's name and portrait size here, so the album still opens, renders and exports on a
-- PC whose library doesn't have it. NULL for the built-in sizes, which paper_size alone names.
ALTER TABLE album_settings ADD COLUMN custom_paper_name TEXT;
ALTER TABLE album_settings ADD COLUMN custom_paper_width_mm REAL;
ALTER TABLE album_settings ADD COLUMN custom_paper_height_mm REAL;
