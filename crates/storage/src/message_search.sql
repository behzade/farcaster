-- Optional index. Install on first history search, including for existing stores.
-- Keep app writes independent of JSON projection and FTS tokenization.
CREATE TABLE message_search_pending (
    ticket INTEGER PRIMARY KEY AUTOINCREMENT,
    session_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    UNIQUE (session_id, item_key),
    FOREIGN KEY (session_id, item_key) REFERENCES transcript_messages(session_id,item_key)
        ON UPDATE CASCADE ON DELETE CASCADE
);
CREATE TABLE message_search_parts (
    id INTEGER PRIMARY KEY,
    session_id INTEGER NOT NULL,
    item_key TEXT NOT NULL,
    text TEXT NOT NULL,
    FOREIGN KEY (session_id, item_key) REFERENCES transcript_messages(session_id,item_key)
        ON UPDATE CASCADE ON DELETE CASCADE
);
CREATE INDEX message_search_source ON message_search_parts(session_id,item_key);
CREATE VIRTUAL TABLE message_search USING fts5(
    text, content='message_search_parts', content_rowid='id', tokenize='unicode61'
);
CREATE TRIGGER message_search_add AFTER INSERT ON message_search_parts BEGIN
    INSERT INTO message_search(rowid,text) VALUES(new.id,new.text);
END;
CREATE TRIGGER message_search_remove AFTER DELETE ON message_search_parts BEGIN
    INSERT INTO message_search(message_search,rowid,text) VALUES('delete',old.id,old.text);
END;
CREATE TRIGGER message_search_insert AFTER INSERT ON transcript_messages BEGIN
    INSERT INTO message_search_pending(session_id,item_key) VALUES(new.session_id,new.item_key)
        ON CONFLICT(session_id,item_key) DO UPDATE SET ticket=excluded.ticket;
END;
CREATE TRIGGER message_search_update AFTER UPDATE OF body ON transcript_messages BEGIN
    INSERT INTO message_search_pending(session_id,item_key) VALUES(new.session_id,new.item_key)
        ON CONFLICT(session_id,item_key) DO UPDATE SET ticket=excluded.ticket;
END;
INSERT INTO message_search_pending(session_id,item_key) SELECT session_id,item_key FROM transcript_messages;
