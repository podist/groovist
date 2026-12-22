-- SPDX-License-Identifier: MIT
-- userdata.db v2: a compact, self-correcting queue.
--
-- A song shuffle's order is saved in its block as its tracks' content hashes, 16 bytes each:
-- a track_ref and queue_track row per track made a 50,000-track shuffle 16 MB of the
-- backed-up file (BAK-2 wants under 5 MB); this is 800 KB. Hashes need no library ids, so
-- they survive a rebuilt library too. queue_track goes; the block's title is the artist's
-- name (NULL: the library). The current track is also saved as a track_ref, so a rescan
-- that adds or removes tracks before it can't move playback onto another song.
DROP TABLE queue_track;
ALTER TABLE queue_block ADD COLUMN tracks BLOB;       -- 'shuffle': content hashes in play order
ALTER TABLE queue_state ADD COLUMN track_ref_id INTEGER REFERENCES track_ref(id) ON DELETE SET NULL;

-- Indexes on references to track_ref: deleting one makes SQLite check each foreign key
-- pointing at it, and saving the queue drops unreferenced ones.
CREATE INDEX playlist_entry_track ON playlist_entry (track_ref_id);
CREATE INDEX queue_block_track ON queue_block (track_ref_id);
