-- Synthetic Messages database, modern layout (macOS 13+ style):
-- nanosecond Apple-epoch dates, attributedBody, AUTOINCREMENT rowids,
-- _SqliteDatabaseProperties identity. Contains NO real data.
CREATE TABLE _SqliteDatabaseProperties (key TEXT, value TEXT, UNIQUE(key));
INSERT INTO _SqliteDatabaseProperties VALUES ('_ClientVersion', '17001');
INSERT INTO _SqliteDatabaseProperties VALUES ('_UniqueIdentifier', 'FIXTURE-0000-1111-2222-333344445555');
CREATE TABLE handle (ROWID INTEGER PRIMARY KEY AUTOINCREMENT UNIQUE, id TEXT NOT NULL, country TEXT, service TEXT NOT NULL, uncanonicalized_id TEXT, person_centric_id TEXT, UNIQUE (id, service));
CREATE TABLE chat (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, style INTEGER, state INTEGER, account_id TEXT, properties BLOB, chat_identifier TEXT, service_name TEXT, room_name TEXT, account_login TEXT, is_archived INTEGER DEFAULT 0, last_addressed_handle TEXT, display_name TEXT, group_id TEXT, is_filtered INTEGER DEFAULT 0, successful_query INTEGER);
CREATE TABLE message (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, text TEXT, replace INTEGER DEFAULT 0, service_center TEXT, handle_id INTEGER DEFAULT 0, subject TEXT, country TEXT, attributedBody BLOB, version INTEGER DEFAULT 0, type INTEGER DEFAULT 0, service TEXT, account TEXT, account_guid TEXT, error INTEGER DEFAULT 0, date INTEGER, date_read INTEGER, date_delivered INTEGER, is_delivered INTEGER DEFAULT 0, is_finished INTEGER DEFAULT 0, is_from_me INTEGER DEFAULT 0, is_read INTEGER DEFAULT 0, cache_has_attachments INTEGER DEFAULT 0, item_type INTEGER DEFAULT 0, other_handle INTEGER DEFAULT 0, group_title TEXT, associated_message_guid TEXT, associated_message_type INTEGER DEFAULT 0, date_edited INTEGER DEFAULT 0, message_summary_info BLOB, thread_originator_guid TEXT);
CREATE TABLE chat_message_join (chat_id INTEGER REFERENCES chat (ROWID) ON DELETE CASCADE, message_id INTEGER REFERENCES message (ROWID) ON DELETE CASCADE, message_date INTEGER DEFAULT 0, PRIMARY KEY (chat_id, message_id));
CREATE TABLE chat_handle_join (chat_id INTEGER REFERENCES chat (ROWID) ON DELETE CASCADE, handle_id INTEGER REFERENCES handle (ROWID) ON DELETE CASCADE, UNIQUE(chat_id, handle_id));
CREATE TABLE attachment (ROWID INTEGER PRIMARY KEY AUTOINCREMENT, guid TEXT UNIQUE NOT NULL, created_date INTEGER DEFAULT 0, filename TEXT, uti TEXT, mime_type TEXT, transfer_state INTEGER DEFAULT 0, is_outgoing INTEGER DEFAULT 0, transfer_name TEXT, total_bytes INTEGER DEFAULT 0);
CREATE TABLE message_attachment_join (message_id INTEGER REFERENCES message (ROWID) ON DELETE CASCADE, attachment_id INTEGER REFERENCES attachment (ROWID) ON DELETE CASCADE, UNIQUE(message_id, attachment_id));

INSERT INTO handle (ROWID, id, service) VALUES (1, '+15550100001', 'iMessage');
INSERT INTO handle (ROWID, id, service) VALUES (2, '+15550100002', 'iMessage');
INSERT INTO handle (ROWID, id, service) VALUES (3, 'friend@example.com', 'iMessage');
INSERT INTO handle (ROWID, id, service) VALUES (4, '+15550100001', 'SMS');

-- 1:1 chat (style 45) and group chat (style 43)
INSERT INTO chat (ROWID, guid, style, chat_identifier, service_name, display_name) VALUES (1, 'iMessage;-;+15550100001', 45, '+15550100001', 'iMessage', '');
INSERT INTO chat (ROWID, guid, style, chat_identifier, service_name, display_name) VALUES (2, 'iMessage;+;chat000000000000000001', 43, 'chat000000000000000001', 'iMessage', 'Family');
INSERT INTO chat (ROWID, guid, style, chat_identifier, service_name, display_name) VALUES (3, 'SMS;-;+15550100001', 45, '+15550100001', 'SMS', NULL);
INSERT INTO chat_handle_join VALUES (1, 1);
INSERT INTO chat_handle_join VALUES (2, 1);
INSERT INTO chat_handle_join VALUES (2, 2);
INSERT INTO chat_handle_join VALUES (2, 3);
INSERT INTO chat_handle_join VALUES (3, 4);
