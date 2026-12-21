-- SPDX-License-Identifier: MIT
-- userdata.db v1: only what the user made and a rescan can't recreate. Backed up (BAK-1),
-- so it stays small (BAK-2) and never holds a content:// URI as a key (LIB-4).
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

CREATE TABLE playlist_entry (               -- PLS-2: a whole album or one track
  playlist_id   INTEGER NOT NULL REFERENCES playlist(id) ON DELETE CASCADE,
  position      INTEGER NOT NULL,
  kind          TEXT NOT NULL CHECK (kind IN ('album', 'track')),
  track_ref_id  INTEGER NOT NULL REFERENCES track_ref(id),
                                            -- an album entry is the album holding this track,
                                            -- so it follows later edits and added tracks
  title         TEXT NOT NULL,              -- shown while the file is missing (PLS-4)
  artist        TEXT NOT NULL,
  PRIMARY KEY (playlist_id, position)
);

CREATE TABLE queue_block (                  -- the block queue, in play order (QUE-1 to QUE-7)
  position      INTEGER PRIMARY KEY,
  kind          TEXT NOT NULL CHECK (kind IN ('album', 'playlist', 'shuffle')),
  track_ref_id  INTEGER REFERENCES track_ref(id),            -- 'album': a track of the album
  playlist_id   INTEGER REFERENCES playlist(id) ON DELETE CASCADE, -- 'playlist'
  CHECK ((kind = 'album') = (track_ref_id IS NOT NULL)),
  CHECK ((kind = 'playlist') = (playlist_id IS NOT NULL))
);

CREATE TABLE queue_track (                  -- a 'shuffle' block's tracks, in their shuffled order
  block         INTEGER NOT NULL REFERENCES queue_block(position) ON DELETE CASCADE ON UPDATE CASCADE,
  position      INTEGER NOT NULL,
  track_ref_id  INTEGER NOT NULL REFERENCES track_ref(id),
  PRIMARY KEY (block, position)
);

CREATE TABLE queue_state (                  -- where playback is; one row
  id           INTEGER PRIMARY KEY CHECK (id = 1),
  block        INTEGER NOT NULL DEFAULT 0,  -- queue_block.position of the current block
  track        INTEGER NOT NULL DEFAULT 0,  -- index of the current track within it
  position_ms  INTEGER NOT NULL DEFAULT 0
);
INSERT INTO queue_state (id) VALUES (1);

CREATE TABLE setting (
  key    TEXT PRIMARY KEY,
  value  TEXT NOT NULL
);
