-- SPDX-License-Identifier: MIT
-- userdata.db v2: a compact, self-correcting queue.
--
-- A song shuffle is saved as what it was drawn from and its seed, and drawn again on load:
-- saving every track made a 50,000-track shuffle 16 MB of the backed-up file (BAK-2 wants
-- under 5 MB), so queue_track goes. The current track is also saved as a track_ref, so a
-- rescan that adds or removes tracks before it can't move playback onto another song.
DROP TABLE queue_track;
ALTER TABLE queue_block ADD COLUMN artist_id INTEGER; -- 'shuffle': the artist; NULL = library
ALTER TABLE queue_block ADD COLUMN seed INTEGER;      -- 'shuffle': its seed (u64 bits)
ALTER TABLE queue_state ADD COLUMN track_ref_id INTEGER REFERENCES track_ref(id) ON DELETE SET NULL;

-- Indexes on references to track_ref: deleting one makes SQLite check each foreign key
-- pointing at it, and saving the queue drops unreferenced ones.
CREATE INDEX playlist_entry_track ON playlist_entry (track_ref_id);
CREATE INDEX queue_block_track ON queue_block (track_ref_id);
