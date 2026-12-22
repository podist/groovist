-- SPDX-License-Identifier: MIT
-- userdata.db v2: a self-correcting queue.
--
-- Song shuffles aren't saved (they last until the app closes), so queue_track goes. The
-- current track is also saved as a track_ref, so a rescan that adds or removes tracks before
-- it can't move playback onto another song.
DROP TABLE queue_track;
ALTER TABLE queue_state ADD COLUMN track_ref_id INTEGER REFERENCES track_ref(id) ON DELETE SET NULL;

-- Indexes on references to track_ref: deleting one makes SQLite check each foreign key
-- pointing at it, and saving the queue drops unreferenced ones.
CREATE INDEX playlist_entry_track ON playlist_entry (track_ref_id);
CREATE INDEX queue_block_track ON queue_block (track_ref_id);
