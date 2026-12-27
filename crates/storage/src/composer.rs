use super::*;

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum StoredAttachment {
    Image {
        image: super::images::StoredImage,
    },
    #[serde(alias = "text_file")]
    File {
        path: PathBuf,
        #[serde(default)]
        inline: bool,
    },
}

impl StateStore {
    pub fn load_composer_sessions(&self) -> Result<Vec<ComposerRecord>, String> {
        self.read_composer_sessions(false)
    }

    pub fn load_composer_buffers(&self) -> Result<Vec<ComposerRecord>, String> {
        self.read_composer_sessions(true)
    }

    fn read_composer_sessions(&self, qualify_all: bool) -> Result<Vec<ComposerRecord>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT s.id, s.client_key, s.locator, c.text, c.cursor, c.selection_start,
                        c.selection_end, c.history_json, c.attachments_json, s.harness, c.text_revision
                   FROM composer_sessions c
                   JOIN sessions s ON s.id = c.session_id",
            )
            .map_err(|error| format!("prepare composer sessions: {error}"))?;
        statement
            .query_map([], |row| {
                let history_json = row.get::<_, String>(7)?;
                let history: Vec<String> =
                    serde_json::from_str(&history_json).map_err(|error| {
                        rusqlite::Error::FromSqlConversionFailure(
                            7,
                            rusqlite::types::Type::Text,
                            Box::new(error),
                        )
                    })?;
                let client_key = row.get::<_, Option<String>>(1)?;
                let locator = row.get::<_, Option<String>>(2)?;
                let target = target_for_session(client_key.as_deref(), locator.as_deref())?;
                let id: i64 = row.get(0)?;
                let target = if let Some(path) = sessions::session_path(&target)
                    && (qualify_all
                        || !self
                            .session_id_for_target(&target, None, None)
                            .is_ok_and(|resolved| resolved == Some(id)))
                {
                    sessions::session_buffer(crate::backend::get(row, 9)?, path)
                } else {
                    target
                };
                Ok(ComposerRecord {
                    target,
                    text: row.get(3)?,
                    text_revision: row.get(10)?,
                    cursor: row.get::<_, u64>(4)?.try_into().unwrap_or(usize::MAX),
                    selection_start: row.get::<_, u64>(5)?.try_into().unwrap_or(usize::MAX),
                    selection_end: row.get::<_, u64>(6)?.try_into().unwrap_or(usize::MAX),
                    history: history.into(),
                    attachments: self
                        .decode_composer_attachments(&row.get::<_, String>(8)?)
                        .map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                8,
                                rusqlite::types::Type::Text,
                                Box::new(std::io::Error::other(error)),
                            )
                        })?,
                })
            })
            .map_err(|error| format!("query composer sessions: {error}"))?
            .map(|row| row.map_err(|error| format!("decode composer session: {error}")))
            .collect()
    }

    fn composer_session_id(&self, buffer: &str) -> Result<Option<i64>, String> {
        match sessions::composer_buffer_parts(buffer) {
            Some((harness, target)) => self.session_id_for_target(target, None, Some(harness)),
            None => self.session_id_for_target(buffer, None, None),
        }
    }

    pub fn save_composer_session(&self, record: &ComposerRecord) -> Result<(), String> {
        let Some(session_id) = self.composer_session_id(&record.target)? else {
            return Ok(());
        };
        let history_json = serde_json::to_string(record.history.as_ref())
            .map_err(|error| format!("encode composer history: {error}"))?;
        let attachments_json = self.encode_composer_attachments(&record.attachments)?;
        self.connection
            .execute(
                "INSERT INTO composer_sessions(
                   session_id, text, cursor, selection_start, selection_end, history_json, updated_ms, attachments_json, text_revision
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(session_id) DO UPDATE SET
                   text=excluded.text,
                   text_revision=excluded.text_revision,
                   cursor=excluded.cursor,
                   selection_start=excluded.selection_start,
                   selection_end=excluded.selection_end,
                   history_json=excluded.history_json,
                   attachments_json=excluded.attachments_json,
                   updated_ms=excluded.updated_ms",
                params![
                    session_id,
                    &record.text,
                    usize_to_i64(record.cursor),
                    usize_to_i64(record.selection_start),
                    usize_to_i64(record.selection_end),
                    history_json,
                    u64_to_i64(now_ms()),
                    attachments_json,
                    &record.text_revision,
                ],
            )
            .map(|_| ())
            .map_err(|error| format!("save composer session {}: {error}", record.target))
    }

    pub fn delete_composer_session(&self, target: &str) -> Result<(), String> {
        let Some(session_id) = self.composer_session_id(target)? else {
            return Ok(());
        };
        self.connection
            .execute(
                "DELETE FROM composer_sessions WHERE session_id=?1",
                [session_id],
            )
            .map(|_| ())
            .map_err(|error| format!("delete composer session {target}: {error}"))
    }

    fn encode_composer_attachments(
        &self,
        attachments: &[ComposerAttachment],
    ) -> Result<String, String> {
        let stored = attachments
            .iter()
            .map(|attachment| {
                Ok(match attachment {
                    ComposerAttachment::Image(image) => StoredAttachment::Image {
                        image: self.encode_prompt_image(image)?,
                    },
                    ComposerAttachment::File { path, inline } => StoredAttachment::File {
                        path: path.clone(),
                        inline: *inline,
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        serde_json::to_string(&stored)
            .map_err(|error| format!("encode composer attachments: {error}"))
    }

    fn decode_composer_attachments(&self, json: &str) -> Result<Vec<ComposerAttachment>, String> {
        let stored: Vec<StoredAttachment> = serde_json::from_str(json)
            .map_err(|error| format!("decode composer attachments: {error}"))?;
        stored
            .into_iter()
            .map(|attachment| {
                Ok(match attachment {
                    StoredAttachment::Image { image } => {
                        ComposerAttachment::Image(self.decode_prompt_image(image)?)
                    }
                    StoredAttachment::File { path, inline } => {
                        ComposerAttachment::File { path, inline }
                    }
                })
            })
            .collect()
    }
}
