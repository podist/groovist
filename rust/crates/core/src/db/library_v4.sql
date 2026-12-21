-- SPDX-License-Identifier: MIT
-- library.db v4: artwork from local files (LIB-11, LIB-12). Thumbnails are files named by
-- the hash of the original image; these columns hold those hashes.

CREATE TABLE library.image (                -- a cover, folder, front or artist image
  folder    TEXT NOT NULL,
  rel_path  TEXT NOT NULL,
  size      INTEGER NOT NULL,
  mtime_ms  INTEGER NOT NULL,
  hash      BLOB NOT NULL,
  PRIMARY KEY (folder, rel_path)
);

ALTER TABLE library.track ADD COLUMN cover BLOB;   -- the embedded cover's hash
ALTER TABLE library.album ADD COLUMN cover BLOB;   -- LIB-11
ALTER TABLE library.artist ADD COLUMN image BLOB;  -- LIB-12

-- Tracks read before covers were kept: read them again (the scan rereads unhashed ones).
UPDATE library.track SET content_hash = NULL;
