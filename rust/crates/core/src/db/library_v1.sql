-- SPDX-License-Identifier: MIT
-- library.db v1: what a scan rebuilds (BAK-2). Not backed up; table names qualified with
-- `library.`, as it's attached to userdata.db's connection. The scanner (M1) fills it.

CREATE TABLE library.track (                -- one audio file
  id            INTEGER PRIMARY KEY,
  folder        TEXT NOT NULL,              -- folder.doc_id
  rel_path      TEXT NOT NULL,
  size          INTEGER NOT NULL,           -- with mtime_ms: rescan only what changed (LIB-3)
  mtime_ms      INTEGER NOT NULL,
  content_hash  BLOB,
  duration_ms   INTEGER,
  codec         TEXT,                       -- 'flac', 'pcm', 'mp3', ...
  sample_rate   INTEGER,
  bit_depth     INTEGER,                    -- NULL for lossy codecs
  channels      INTEGER,
  bitrate       INTEGER,                    -- average, bits per second
  album_id      INTEGER REFERENCES album(id) ON DELETE SET NULL,
  UNIQUE (folder, rel_path)
);
CREATE INDEX library.track_hash ON track (content_hash);
CREATE INDEX library.track_album ON track (album_id);

CREATE TABLE library.tag (                  -- every tag field as read from the file (LIB-2)
  track_id  INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE,
  field     TEXT NOT NULL,                  -- upper case, as userdata's edit.field
  ord       INTEGER NOT NULL,               -- multi-value fields keep their order
  value     TEXT NOT NULL,
  PRIMARY KEY (track_id, field, ord)
);

CREATE TABLE library.artist (
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL UNIQUE,
  sort_name  TEXT NOT NULL                  -- LIB-13
);

CREATE TABLE library.album (                -- a grouping of tracks (LIB-5 to LIB-7)
  id            INTEGER PRIMARY KEY,
  title         TEXT NOT NULL,
  artist_id     INTEGER REFERENCES artist(id) ON DELETE SET NULL, -- the album artist
  compilation   INTEGER NOT NULL DEFAULT 0, -- LIB-8
  sort_date     TEXT,                       -- LIB-9: ISO date or year; NULL = undated
  release_type  TEXT NOT NULL DEFAULT 'album' -- LIB-10
);
