-- SPDX-License-Identifier: MIT
-- library.db v5: every image in a folder is noted, and only read when an album needs it,
-- so an image's hash may be NULL (not read yet). The table only holds what a scan rebuilds.

DROP TABLE library.image;

CREATE TABLE library.image (                -- an image file in a picked folder
  folder    TEXT NOT NULL,
  rel_path  TEXT NOT NULL,
  size      INTEGER NOT NULL,
  mtime_ms  INTEGER NOT NULL,
  hash      BLOB,                           -- its thumbnail; NULL until it's read
  PRIMARY KEY (folder, rel_path)
);
