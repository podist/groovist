-- SPDX-License-Identifier: MIT
-- userdata.db v5: part of a playlist in the queue. `play next` during a playlist splits its
-- block after the playing entry; each part names the entry it starts at and the one it stops
-- before (playlist_entry ids, NULL for the playlist's start or end). No foreign keys: an
-- entry removed from the playlist leaves the part to cope (a gone start drops it, a gone end
-- runs it to the playlist's end).
ALTER TABLE queue_block ADD COLUMN from_entry INTEGER;
ALTER TABLE queue_block ADD COLUMN until_entry INTEGER;
