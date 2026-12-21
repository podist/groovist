-- SPDX-License-Identifier: MIT
-- library.db v7: the path rules (LIB-16) now read ` _ ` as ` - ` and trust an artist folder
-- its files name. Tags from the path are made when a file is stored, so files with none of
-- their own are read again. Every later change to those rules needs a step like this one.

UPDATE library.track SET content_hash = NULL
WHERE id IN (SELECT track_id FROM library.tag WHERE inferred)
   OR id NOT IN (
     SELECT track_id FROM library.tag WHERE field IN ('TITLE', 'ARTIST', 'ALBUMARTIST', 'ALBUM')
   );
