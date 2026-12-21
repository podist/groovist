-- SPDX-License-Identifier: MIT
-- userdata.db v1: only what the user made and a rescan can't recreate. Backed up (BAK-1),
-- so it stays small (BAK-2) and never holds a content:// URI as a key (LIB-4). It uses a
-- rollback journal, not WAL: every commit is in the file itself, which is all backup copies.
--
-- Tracks are referenced through track_ref: the picked folder's document ID (stable across
-- a restore, unlike its URI) plus the path inside it, and a content hash to rematch moved
-- or renamed files (BAK-4). Rematching updates track_ref alone; everything else points at it.

CREATE TABLE folder (                       -- a picked music folder (LIB-1)
  doc_id    TEXT PRIMARY KEY,               -- DocumentsContract tree document ID, e.g. 'primary:Music'
  tree_uri  TEXT NOT NULL,                  -- to open it; its permission isn't restored with a backup
  added_at  INTEGER NOT NULL
);

CREATE TABLE track_ref (
  id            INTEGER PRIMARY KEY,
  folder        TEXT NOT NULL,              -- folder.doc_id; no foreign key: removing a folder
                                            -- keeps playlists' entries, shown as missing (PLS-4)
  rel_path      TEXT NOT NULL,              -- '/'-separated, inside the folder
  content_hash  BLOB,                       -- NULL until the scanner has hashed the file
  UNIQUE (folder, rel_path)
);

CREATE TABLE edit (                         -- a tag overlay (MET-2): overrides the file's value
  track_ref_id  INTEGER NOT NULL REFERENCES track_ref(id) ON DELETE CASCADE,
  field         TEXT NOT NULL,              -- tag key, upper case as Vorbis comments: 'ALBUM'
  value         TEXT,                       -- JSON array of strings (multi-value); NULL = removed
  original      TEXT,                       -- the file's value when edited (MET-5); NULL = absent
  written       INTEGER NOT NULL DEFAULT 0, -- also written to the file (MET-3)
  edited_at     INTEGER NOT NULL,
  PRIMARY KEY (track_ref_id, field)
);

CREATE TABLE playlist (                     -- PLS-1
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL,
  created_at  INTEGER NOT NULL
);

-- Albums in playlists and the queue are stored by their own identity (release ID, else title
-- and album artist, as LIB-5 groups them), so they follow the album, not one file (PLS-2).
-- The anchor track is a fallback for when that identity no longer matches any album (an
-- album-wide edit renamed it); the app moves entries along with such edits.
--
-- Positions are plain columns, not keys: reordering shifts them without tripping a
-- uniqueness check midway.

CREATE TABLE playlist_entry (               -- PLS-2: a whole album or one track
  id             INTEGER PRIMARY KEY,
  playlist_id    INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
  position       INTEGER NOT NULL,
  kind           TEXT NOT NULL CHECK (kind IN ('album', 'track')),
  track_ref_id   INTEGER NOT NULL REFERENCES track_ref(id), -- the track, or the album's anchor
  title          TEXT NOT NULL,             -- the album's or track's title, as last seen
  artist         TEXT NOT NULL,             -- its album artist or track artist
  mb_release_id  TEXT                       -- 'album' entries, when the tags have one
);
CREATE INDEX playlist_entry_order ON playlist_entry (playlist_id, position);

CREATE TABLE queue_block (                  -- the block queue (QUE-1 to QUE-7)
  id             INTEGER PRIMARY KEY,
  position       INTEGER NOT NULL,          -- play order
  kind           TEXT NOT NULL CHECK (kind IN ('album', 'playlist', 'shuffle')),
  track_ref_id   INTEGER REFERENCES track_ref(id),         -- 'album': its anchor track
  title          TEXT,                      -- 'album': identity as in playlist_entry
  artist         TEXT,
  mb_release_id  TEXT,
  playlist_id    INTEGER REFERENCES playlist(id) ON DELETE CASCADE, -- 'playlist'
  CHECK ((kind = 'album') = (track_ref_id IS NOT NULL AND title IS NOT NULL AND artist IS NOT NULL)),
  CHECK ((kind = 'playlist') = (playlist_id IS NOT NULL))
);
CREATE INDEX queue_block_order ON queue_block (position);

CREATE TABLE queue_track (                  -- a 'shuffle' block's tracks, in their shuffled order
  id            INTEGER PRIMARY KEY,
  block_id      INTEGER NOT NULL REFERENCES queue_block(id) ON DELETE CASCADE,
  position      INTEGER NOT NULL,
  track_ref_id  INTEGER NOT NULL REFERENCES track_ref(id)
);
CREATE INDEX queue_track_order ON queue_track (block_id, position);

CREATE TABLE queue_state (                  -- where playback is; one row
  id           INTEGER PRIMARY KEY CHECK (id = 1),
  block_id     INTEGER REFERENCES queue_block(id) ON DELETE SET NULL, -- NULL: nothing queued
  track        INTEGER NOT NULL DEFAULT 0,  -- index of the current track within the block
  position_ms  INTEGER NOT NULL DEFAULT 0
);
INSERT INTO queue_state (id) VALUES (1);

CREATE TABLE setting (
  key    TEXT PRIMARY KEY,
  value  TEXT NOT NULL
);
