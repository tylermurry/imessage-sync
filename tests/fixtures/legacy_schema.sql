-- Synthetic Messages database, legacy layout (pre-10.13 style):
-- second-precision Apple-epoch dates, no attributedBody, no attachments
-- tables, plain INTEGER PRIMARY KEY rowids, no database identifier.
CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT NOT NULL, service TEXT);
CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, guid TEXT, style INTEGER, chat_identifier TEXT, display_name TEXT);
CREATE TABLE message (ROWID INTEGER PRIMARY KEY, guid TEXT, text TEXT, handle_id INTEGER DEFAULT 0, service TEXT, date INTEGER, is_from_me INTEGER DEFAULT 0);
CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
CREATE TABLE chat_handle_join (chat_id INTEGER, handle_id INTEGER);

INSERT INTO handle VALUES (1, '+15550100009', 'SMS');
INSERT INTO chat VALUES (1, 'SMS;-;+15550100009', 45, '+15550100009', NULL);
INSERT INTO chat_handle_join VALUES (1, 1);
