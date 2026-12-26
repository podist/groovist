-- SPDX-License-Identifier: MIT
-- userdata.db v5: part of a playlist in the queue. `play next` during a playlist splits its
-- block after the playing entry: the playing part holds just its entries, the rest every
-- other. `part` names them by playlist_entry id: NULL for every entry, 'only:1,2' or
-- 'except:1,2'. No foreign keys: an entry removed from the playlist just leaves its part.
ALTER TABLE queue_block ADD COLUMN part TEXT;
