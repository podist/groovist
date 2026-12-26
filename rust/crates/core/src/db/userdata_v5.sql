-- SPDX-License-Identifier: MIT
-- userdata.db v5: part of a playlist in the queue. `play next` during a playlist splits its
-- block after the playing entry: the playing part holds just its entries, the rest every
-- other. `part` names them by playlist_entry id: NULL for every entry, 'only:1,2' or
-- 'except:1,2'. No foreign keys: an entry removed from the playlist just leaves its part.
ALTER TABLE queue_block ADD COLUMN part TEXT;

-- So a part never takes in a new entry by an old one's id, entry ids are never reused:
-- the table is rebuilt with AUTOINCREMENT (SQLite can't add it in place). Nothing refers
-- to an entry by foreign key.
CREATE TABLE playlist_entry_v5 (
  id             INTEGER PRIMARY KEY AUTOINCREMENT,
  playlist_id    INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
  position       INTEGER NOT NULL,
  kind           TEXT NOT NULL CHECK (kind IN ('album', 'track')),
  track_ref_id   INTEGER NOT NULL REFERENCES track_ref(id), -- the track, or the album's anchor
  title          TEXT NOT NULL,             -- the album's or track's title, as last seen
  artist         TEXT NOT NULL,             -- its album artist or track artist
  mb_release_id  TEXT                       -- 'album' entries, when the tags have one
);
INSERT INTO playlist_entry_v5 SELECT id, playlist_id, position, kind, track_ref_id, title, artist, mb_release_id FROM playlist_entry;
DROP TABLE playlist_entry;
ALTER TABLE playlist_entry_v5 RENAME TO playlist_entry;
CREATE INDEX playlist_entry_order ON playlist_entry (playlist_id, position);
CREATE INDEX playlist_entry_track ON playlist_entry (track_ref_id);
