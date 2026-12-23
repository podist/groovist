-- SPDX-License-Identifier: MIT
-- userdata.db v3: playlists in the queue (QUE-4, QUE-6). A playlist block is rebuilt from the
-- playlist's entries when the queue loads, so it follows edits; one from `shuffle albums` on a
-- playlist keeps the seed its entries were shuffled with.
ALTER TABLE queue_block ADD COLUMN seed INTEGER;
