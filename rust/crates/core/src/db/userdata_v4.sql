-- SPDX-License-Identifier: MIT
-- userdata.db v4: a single song in the queue, put there from search. A 'track' block names its
-- song by track_ref. SQLite can't change a CHECK, so the table is rebuilt; dropping the old
-- one empties queue_state's block (ON DELETE SET NULL), which is put back after.
CREATE TEMP TABLE v4_state AS SELECT block_id FROM queue_state;

CREATE TABLE queue_block_v4 (
  id             INTEGER PRIMARY KEY,
  position       INTEGER NOT NULL,          -- play order
  kind           TEXT NOT NULL CHECK (kind IN ('album', 'playlist', 'shuffle', 'track')),
  track_ref_id   INTEGER REFERENCES track_ref(id),         -- 'album': its anchor; 'track': the song
  title          TEXT,                      -- 'album': identity as in playlist_entry
  artist         TEXT,
  mb_release_id  TEXT,
  playlist_id    INTEGER REFERENCES playlist(id) ON DELETE CASCADE, -- 'playlist'
  seed           INTEGER,
  CHECK ((kind = 'album') = (track_ref_id IS NOT NULL AND title IS NOT NULL AND artist IS NOT NULL)),
  CHECK ((kind = 'playlist') = (playlist_id IS NOT NULL)),
  CHECK (kind <> 'track' OR track_ref_id IS NOT NULL)
);
INSERT INTO queue_block_v4 (id, position, kind, track_ref_id, title, artist, mb_release_id, playlist_id, seed)
  SELECT id, position, kind, track_ref_id, title, artist, mb_release_id, playlist_id, seed FROM queue_block;
DROP TABLE queue_block;
ALTER TABLE queue_block_v4 RENAME TO queue_block;
CREATE INDEX queue_block_order ON queue_block (position);
CREATE INDEX queue_block_track ON queue_block (track_ref_id);

UPDATE queue_state SET block_id = (SELECT block_id FROM v4_state);
DROP TABLE v4_state;
