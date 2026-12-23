-- SPDX-License-Identifier: MIT
-- library.db v10: the file's own values for each field a user edit overrides (MET-2, MET-5).
-- `library.tag` holds the values in effect, file and edits together, so everything that
-- reads tags sees the edits; a revert puts the file's values back from here.

CREATE TABLE library.file_tag (
  track_id  INTEGER NOT NULL REFERENCES track(id) ON DELETE CASCADE,
  field     TEXT NOT NULL,
  value     TEXT,                           -- JSON array of the file's values; NULL = absent
  inferred  INTEGER NOT NULL DEFAULT 0,     -- the values came from the path (LIB-16)
  PRIMARY KEY (track_id, field)
);
