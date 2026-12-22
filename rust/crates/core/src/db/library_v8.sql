-- SPDX-License-Identifier: MIT
-- library.db v8: each listed file's document ID, as its provider gave it, so the player can
-- open a track (a provider's IDs needn't follow paths). Rewritten from every listing; empty
-- until a folder's next scan.

CREATE TABLE library.document (
  folder    TEXT NOT NULL,                  -- folder.doc_id
  rel_path  TEXT NOT NULL,
  doc_id    TEXT NOT NULL,
  PRIMARY KEY (folder, rel_path)
) WITHOUT ROWID;
