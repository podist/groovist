-- SPDX-License-Identifier: MIT
-- library.db v12: each track's embedded cover as a COVER field, its thumbnail hash in hex,
-- so a cover edit replaces it like any other field (MET-6); new scans store it themselves.
INSERT OR IGNORE INTO library.tag (track_id, field, ord, value, inferred)
  SELECT id, 'COVER', 0, lower(hex(cover)), 0 FROM library.track WHERE cover IS NOT NULL;
