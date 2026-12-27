-- SPDX-License-Identifier: MIT
-- library.db v13: artist photos from Wikimedia Commons (ONL-5), by artist name (artist
-- rows are rebuilt by every regroup), for the artists list where there's no local image.
-- Kept only while artist info and artist photos are on.

CREATE TABLE library.artist_photo (
  name  TEXT PRIMARY KEY,
  hash  BLOB NOT NULL                       -- its thumbnail's
);
