-- SPDX-License-Identifier: MIT
-- library.db v6: tags worked out from a file's path, for files with none (LIB-16), are kept
-- apart from the file's own. Files with none of the naming tags are read again, so they get
-- them.

ALTER TABLE library.tag ADD COLUMN inferred INTEGER NOT NULL DEFAULT 0; -- from the path

UPDATE library.track SET content_hash = NULL
WHERE id NOT IN (
  SELECT track_id FROM library.tag WHERE field IN ('TITLE', 'ARTIST', 'ALBUMARTIST', 'ALBUM')
);
