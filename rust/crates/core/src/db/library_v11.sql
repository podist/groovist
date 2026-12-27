-- SPDX-License-Identifier: MIT
-- library.db v11: online requests (ONL-3, PRV-6). Kept in library.db, which isn't backed up,
-- so the log never leaves the phone.

CREATE TABLE library.request_log (          -- every request made, newest last (PRV-6)
  id      INTEGER PRIMARY KEY,
  at_ms   INTEGER NOT NULL,                 -- Unix milliseconds
  host    TEXT NOT NULL,
  what    TEXT NOT NULL,                    -- the path and query asked for
  status  INTEGER NOT NULL                  -- HTTP status; 0 = no answer
);

CREATE TABLE library.net_cache (            -- answers kept until `refresh` (ONL-3)
  url         TEXT PRIMARY KEY,
  body        BLOB NOT NULL,
  fetched_ms  INTEGER NOT NULL
);
