-- SPDX-License-Identifier: MIT
-- library.db v2: files in a picked folder that have an audio extension but couldn't be
-- read, so a rescan skips them until their size or modified time changes (LIB-3).

CREATE TABLE library.unreadable (
  folder    TEXT NOT NULL,
  rel_path  TEXT NOT NULL,
  size      INTEGER NOT NULL,
  mtime_ms  INTEGER NOT NULL,
  PRIMARY KEY (folder, rel_path)
);
