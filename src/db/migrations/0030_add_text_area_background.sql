-- Text areas get a background colour with opacity (alpha 0 = no background, the default, so
-- existing text looks as before) and an even margin between the area's edge and its text.
ALTER TABLE album_text_areas ADD COLUMN background_color INTEGER NOT NULL DEFAULT 16777215;
ALTER TABLE album_text_areas ADD COLUMN background_alpha INTEGER NOT NULL DEFAULT 0;
ALTER TABLE album_text_areas ADD COLUMN margin_mm REAL NOT NULL DEFAULT 0;
