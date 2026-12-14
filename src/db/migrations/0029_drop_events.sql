-- The Events feature (automatic time/place clustering) was removed; drop its tables.
-- event_images first: it references events(id).
DROP TABLE IF EXISTS event_images;
DROP TABLE IF EXISTS events;
