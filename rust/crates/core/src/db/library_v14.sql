-- SPDX-License-Identifier: MIT
-- library.db v14: `.lrc` files beside songs (PLY-14), read by the scan, their text stored
-- so showing lyrics needs no file access. Rebuilt by a rescan like the rest of library.db.

CREATE TABLE library.lyrics_file (
  folder    TEXT NOT NULL,
  rel_path  TEXT NOT NULL,
  size      INTEGER NOT NULL,
  mtime_ms  INTEGER NOT NULL,
  text      TEXT NOT NULL,
  PRIMARY KEY (folder, rel_path)
) WITHOUT ROWID;
