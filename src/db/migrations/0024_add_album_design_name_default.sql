-- Designs get a name (shown in the Designs strip, renamable) and a default flag: every album
-- has a Default Page design (and, when double-sided, a Default Spread) that new pages use and
-- that can't be deleted. The defaults themselves are created by `designs::ensure_defaults`.
ALTER TABLE album_designs ADD COLUMN name TEXT NOT NULL DEFAULT '';
ALTER TABLE album_designs ADD COLUMN is_default INTEGER NOT NULL DEFAULT 0;
-- Existing designs keep the name the strip showed: "Design N" in creation order per album.
UPDATE album_designs SET name = 'Design ' || (
    SELECT COUNT(*) FROM album_designs d WHERE d.album_id = album_designs.album_id AND d.id <= album_designs.id
);
