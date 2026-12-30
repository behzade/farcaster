use super::*;
use serde_json::Value;

const SEARCH_PROJECTION_VERSION: &str = "3";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MessageHit {
    pub session_id: i64,
    pub user: bool,
    pub excerpt: String,
    pub prefix: String,
    pub occurrence: usize,
}

impl SharedStateStore {
    /// Run off the UI thread. The queue survives interruptions and coalesces streaming edits.
    pub fn search_messages(
        &self,
        query: &str,
        cancelled: impl Fn() -> bool,
    ) -> Result<Vec<MessageHit>, String> {
        let Some(expression) = match_expression(query) else {
            return Ok(Vec::new());
        };
        self.with_transcript_connection(|store| {
            search(&mut store.connection, &expression, cancelled)
                .map_err(|error| format!("Search conversation history: {error}"))
        })
    }
}

// Quote every word so pasted code, operators and unbalanced quotes are literal.
fn match_expression(query: &str) -> Option<String> {
    let words = query
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .map(|word| format!("\"{}\"*", word.replace('"', "\"\"")))
        .collect::<Vec<_>>();
    (!words.is_empty()).then(|| words.join(" AND "))
}

fn search(
    db: &mut Connection,
    query: &str,
    cancelled: impl Fn() -> bool,
) -> rusqlite::Result<Vec<MessageHit>> {
    let current = |db: &Connection| {
        db.prepare_cached("SELECT 1 FROM meta WHERE key='message_search_projection' AND value=?1")?
            .exists([SEARCH_PROJECTION_VERSION])
    };
    if !current(db)? {
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // Another search may have installed the index while we waited for the writer.
        if !tx.table_exists(None, "message_search_pending")? {
            tx.execute_batch(include_str!("message_search.sql"))?;
        } else if !current(&tx)? {
            // Existing excerpts and jump offsets were based on raw assistant
            // text. Refresh just the indexed replies via the normal queue.
            tx.execute_batch(
                "INSERT OR IGNORE INTO message_search_pending(session_id,item_key)
                 SELECT p.session_id,p.item_key FROM message_search_parts p
                 JOIN transcript_messages m USING(session_id,item_key) WHERE m.user_message=0",
            )?;
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value) VALUES('message_search_projection',?1)",
            [SEARCH_PROJECTION_VERSION],
        )?;
        tx.commit()?;
    }
    // Finish the backlog present at the start. A streaming session cannot keep a
    // search waiting forever. Newer edits stay queued and hide stale matches.
    let through: i64 = db.query_row(
        "SELECT coalesce(max(ticket),0) FROM message_search_pending",
        [],
        |r| r.get(0),
    )?;
    while !cancelled() {
        if through == 0 || !index_batch(db, through)? {
            return find_matches(db, query);
        }
    }
    Ok(Vec::new())
}

fn find_matches(db: &Connection, query: &str) -> rusqlite::Result<Vec<MessageHit>> {
    // Limit the ranked set before numbering repeated messages in transcript order.
    let mut statement = db.prepare_cached(
        "WITH hits AS MATERIALIZED (
            SELECT p.session_id, m.user_message, m.ordinal, p.id, rank,
                   snippet(message_search,0,'','','',16) AS excerpt, substr(p.text,1,80) AS prefix
            FROM message_search
            JOIN message_search_parts p ON p.id=message_search.rowid
            JOIN transcript_messages m USING (session_id, item_key)
            WHERE message_search MATCH ?1 AND NOT EXISTS (
                SELECT 1 FROM message_search_pending q WHERE q.session_id=p.session_id AND q.item_key=p.item_key
            )
            ORDER BY rank LIMIT 100
        )
        SELECT session_id,user_message,excerpt,prefix,
               row_number() OVER (PARTITION BY session_id,user_message,prefix,excerpt ORDER BY ordinal,id)-1
        FROM hits ORDER BY rank,session_id DESC,ordinal,id")?;
    statement
        .query_map([query], |r| {
            Ok(MessageHit {
                session_id: r.get(0)?,
                user: r.get(1)?,
                excerpt: r.get(2)?,
                prefix: r.get(3)?,
                occurrence: r.get(4)?,
            })
        })?
        .collect()
}

fn index_batch(db: &mut Connection, through: i64) -> rusqlite::Result<bool> {
    // Parse outside the write transaction. Keep only the visible text of each message.
    let batch = db
        .prepare_cached(
            "SELECT q.ticket, q.session_id, q.item_key, m.body, s.harness FROM message_search_pending q
             JOIN sessions s ON s.id=q.session_id
             LEFT JOIN transcript_messages m USING (session_id, item_key)
             WHERE q.ticket<=?1 ORDER BY q.ticket LIMIT 128",
        )?
        .query_map([through], |r| {
            let backend = r.get::<_, String>(4)?.parse().ok();
            let parts = r
                .get_ref(3)?
                .as_str()
                .ok()
                .and_then(|body| serde_json::from_str::<Value>(body).ok())
                .map(|message| farcaster_conversation::searchable_text(&message, backend))
                .unwrap_or_default();
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                parts,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if batch.is_empty() {
        return Ok(false);
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    {
        let mut clear = tx.prepare_cached(
            "DELETE FROM message_search_parts WHERE session_id=?1 AND item_key=?2",
        )?;
        let mut insert = tx.prepare_cached(
            "INSERT INTO message_search_parts(session_id,item_key,text) VALUES(?1,?2,?3)",
        )?;
        let mut done = tx.prepare_cached(
            "DELETE FROM message_search_pending WHERE ticket=?1 AND session_id=?2 AND item_key=?3",
        )?;
        for (ticket, session, key, parts) in batch {
            // A concurrent edit replaces the ticket, invalidating this batch's copy.
            if done.execute(params![ticket, session, key])? == 0 {
                continue;
            }
            clear.execute(params![session, key])?;
            for text in parts {
                insert.execute(params![session, key, text])?;
            }
        }
    }
    tx.commit()?;
    Ok(true)
}

#[cfg(test)]
#[path = "message_search_tests.rs"]
mod tests;
