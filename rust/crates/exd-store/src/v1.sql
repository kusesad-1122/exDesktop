CREATE TABLE accounts (
    account_id INTEGER PRIMARY KEY, label TEXT NOT NULL, data_dir TEXT NOT NULL UNIQUE
) STRICT;
CREATE TABLE message_archive (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
    chat_id INTEGER NOT NULL, message_id INTEGER NOT NULL, sent_at INTEGER NOT NULL,
    body TEXT NOT NULL, media TEXT,
    UNIQUE(account_id,chat_id,message_id)
) STRICT;
-- Deletion is a marker over a frozen archive row. Both share a single FTS index.
CREATE TABLE deleted_messages (
    account_id INTEGER NOT NULL, chat_id INTEGER NOT NULL, message_id INTEGER NOT NULL,
    deleted_at INTEGER NOT NULL, admin_batch INTEGER NOT NULL CHECK(admin_batch IN (0,1)),
    PRIMARY KEY(account_id,chat_id,message_id),
    FOREIGN KEY(account_id,chat_id,message_id)
        REFERENCES message_archive(account_id,chat_id,message_id) ON DELETE CASCADE
) STRICT;
CREATE TABLE message_edits (
    id INTEGER PRIMARY KEY, account_id INTEGER NOT NULL, chat_id INTEGER NOT NULL,
    message_id INTEGER NOT NULL, edited_at INTEGER NOT NULL, body TEXT NOT NULL, media TEXT,
    FOREIGN KEY(account_id,chat_id,message_id)
        REFERENCES message_archive(account_id,chat_id,message_id) ON DELETE CASCADE
) STRICT;
CREATE INDEX edits_by_message ON message_edits(account_id,chat_id,message_id,edited_at);
CREATE TABLE hidden_topics (
    account_id INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
    chat_id INTEGER NOT NULL, topic_id INTEGER NOT NULL, PRIMARY KEY(account_id,chat_id,topic_id)
) STRICT;
CREATE TABLE radar_hits (
    account_id INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
    chat_id INTEGER NOT NULL, message_id INTEGER NOT NULL,
    keyword TEXT NOT NULL, hit_at INTEGER NOT NULL,
    PRIMARY KEY(account_id,chat_id,message_id,keyword)
) STRICT;
CREATE TABLE settings_presets (
    account_id INTEGER NOT NULL REFERENCES accounts ON DELETE CASCADE,
    name TEXT NOT NULL, synced INTEGER NOT NULL CHECK(synced IN (0,1)), payload TEXT NOT NULL,
    PRIMARY KEY(account_id,synced,name)
) STRICT;
CREATE VIRTUAL TABLE archive_fts USING fts5(body,content='message_archive',content_rowid='id');
CREATE TRIGGER archive_insert AFTER INSERT ON message_archive BEGIN
    INSERT INTO archive_fts(rowid,body) VALUES(new.id,new.body);
END;
CREATE TRIGGER archive_delete AFTER DELETE ON message_archive BEGIN
    INSERT INTO archive_fts(archive_fts,rowid,body) VALUES('delete',old.id,old.body);
END;
CREATE TRIGGER archive_update AFTER UPDATE OF body ON message_archive BEGIN
    INSERT INTO archive_fts(archive_fts,rowid,body) VALUES('delete',old.id,old.body);
    INSERT INTO archive_fts(rowid,body) VALUES(new.id,new.body);
END;
PRAGMA user_version=1;
