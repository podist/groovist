-- SPDX-License-Identifier: MIT
-- library.db v3: albums and artists as grouping builds them (LIB-5 to LIB-13). Grouping
-- rebuilds both tables from the tracks' tags after every scan, so v1's are replaced.

DROP TABLE library.album;
DROP TABLE library.artist;

CREATE TABLE library.artist (               -- an album artist (the artist list's unit)
  id         INTEGER PRIMARY KEY,
  name       TEXT NOT NULL UNIQUE,
  sort_name  TEXT NOT NULL                  -- LIB-13: the sort tag, or the name without a leading "The"
);

CREATE TABLE library.album (                -- a grouping of tracks (LIB-5 to LIB-7)
  id             INTEGER PRIMARY KEY,
  title          TEXT NOT NULL,
  artist         TEXT NOT NULL,             -- the album artist(s) as shown
  mb_release_id  TEXT,
  compilation    INTEGER NOT NULL DEFAULT 0, -- LIB-8
  sort_date      TEXT,                      -- LIB-9: original date, else date; NULL = undated
  release_date   TEXT,                      -- DATE, for "1973 · this release 2011"
  release_type   TEXT NOT NULL DEFAULT 'album', -- LIB-10
  track_count    INTEGER NOT NULL,
  duration_ms    INTEGER NOT NULL
);
CREATE INDEX library.album_sort ON album (sort_date, title);

CREATE TABLE library.album_artist (         -- multi-value album artists, in tag order
  album_id   INTEGER NOT NULL REFERENCES album(id) ON DELETE CASCADE,
  artist_id  INTEGER NOT NULL REFERENCES artist(id) ON DELETE CASCADE,
  ord        INTEGER NOT NULL,
  PRIMARY KEY (album_id, ord)
);
CREATE INDEX library.album_artist_artist ON album_artist (artist_id);

ALTER TABLE library.track ADD COLUMN disc INTEGER;    -- from DISCNUMBER, for the album's order
ALTER TABLE library.track ADD COLUMN number INTEGER;  -- from TRACKNUMBER
