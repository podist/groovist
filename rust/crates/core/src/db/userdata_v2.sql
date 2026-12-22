-- SPDX-License-Identifier: MIT
-- userdata.db v2: indexes on every reference to track_ref, so deleting a track_ref (SQLite
-- checks each foreign key pointing at it) and finding unreferenced ones don't scan whole
-- tables: saving a 50,000-track shuffle took 38 s without them.
CREATE INDEX playlist_entry_track ON playlist_entry (track_ref_id);
CREATE INDEX queue_block_track ON queue_block (track_ref_id);
CREATE INDEX queue_track_track ON queue_track (track_ref_id);
