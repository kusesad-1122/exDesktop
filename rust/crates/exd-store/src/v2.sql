ALTER TABLE message_archive ADD COLUMN sender_id INTEGER;
ALTER TABLE message_archive ADD COLUMN topic_id INTEGER;
ALTER TABLE message_archive ADD COLUMN reply_to_id INTEGER;
ALTER TABLE message_archive ADD COLUMN edit_date INTEGER NOT NULL DEFAULT 0;
ALTER TABLE message_archive ADD COLUMN pending_content_edit INTEGER;
PRAGMA user_version=2;
