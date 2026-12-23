-- SPDX-License-Identifier: MIT
-- userdata.db v5: the images cover edits name (MET-6): a fetched cover, and a written file's
-- old front cover, kept for a revert (MET-5). Each is named by its hash in hex, as the
-- COVER field holds it; one no edit names any more is deleted.
CREATE TABLE cover_image (
  hash   TEXT PRIMARY KEY,
  image  BLOB NOT NULL
);
