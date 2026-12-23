-- SPDX-License-Identifier: MIT
-- library.db v12: covers as edits (MET-6).
-- Each track's embedded cover as a ~COVER field, its thumbnail hash in hex, so a cover edit
-- replaces it like any other field; new scans store it themselves.
INSERT OR IGNORE INTO library.tag (track_id, field, ord, value, inferred)
  SELECT id, '~COVER', 0, lower(hex(cover)), 0 FROM library.track WHERE cover IS NOT NULL;

-- The images cover edits name: a fetched cover, and a written file's old front cover, kept
-- for a revert (MET-5). Named by the hex of their hash, as the ~COVER field holds it. Here,
-- not in userdata.db, so images stay out of backups (BAK-2); an unwritten cover edit whose
-- image is gone (a restore) is dropped.
CREATE TABLE library.cover_image (
  hash   TEXT PRIMARY KEY,
  image  BLOB NOT NULL,
  mime   TEXT              -- as the file named it, so it goes back as it was
);
