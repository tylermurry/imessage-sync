-- Synthetic database whose message table lacks required columns.
CREATE TABLE handle (ROWID INTEGER PRIMARY KEY, id TEXT);
CREATE TABLE chat (ROWID INTEGER PRIMARY KEY, guid TEXT);
CREATE TABLE message (ROWID INTEGER PRIMARY KEY, body TEXT, ts INTEGER);
CREATE TABLE chat_message_join (chat_id INTEGER, message_id INTEGER);
