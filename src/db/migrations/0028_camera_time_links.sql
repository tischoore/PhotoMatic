-- Set Time Correction's camera links: two cameras (top-level directories; '' is the project
-- root) related by a photo of the same moment in each. dir_a < dir_b. offset_seconds is what to
-- add to dir_b's date_taken to put it on dir_a's clock, from the photos' original date_taken.
CREATE TABLE camera_time_links (
    dir_a          TEXT NOT NULL,
    dir_b          TEXT NOT NULL,
    key_a          TEXT NOT NULL,
    key_b          TEXT NOT NULL,
    offset_seconds INTEGER NOT NULL,
    created_at     TEXT NOT NULL,
    PRIMARY KEY (dir_a, dir_b)
);

-- The master camera every other camera's time is corrected to: '' is the project root, NULL
-- means none chosen (the camera with the most photos is used).
ALTER TABLE project_settings ADD COLUMN time_master_dir TEXT;
