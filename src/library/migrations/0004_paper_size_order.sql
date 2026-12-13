-- Paper lists keep the standard sizes in their usual order (A0..A10, B.., C.., Letter..):
-- seeded sizes get their index here; sizes the user adds come after them, by name.
ALTER TABLE paper_sizes ADD COLUMN position INTEGER NOT NULL DEFAULT 1000000;
