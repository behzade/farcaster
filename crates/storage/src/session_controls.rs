use super::*;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "control", content = "value", rename_all = "snake_case")]
pub enum SessionControlSelection {
    Model(Box<crate::protocol::Model>),
    Effort(Option<String>),
    ServiceTier(Option<String>),
}

impl StateStore {
    pub fn save_session_control_selection(
        &mut self,
        harness: Backend,
        project: &Path,
        session: &Path,
        selection: &SessionControlSelection,
    ) -> Result<(), String> {
        let locator = sessions::normalize_session_path(session);
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start session selection save: {error}"))?;
        let now = u64_to_i64(now_ms());
        let project_id = ensure_project(&tx, project, now)?;
        let id = ensure_locator_session(
            &tx,
            harness,
            &locator.to_string_lossy(),
            project_id,
            project,
        )?;
        append_selection(&tx, id, now, selection)?;
        tx.commit()
            .map_err(|error| format!("commit session selection: {error}"))
    }

    pub fn save_app_session_controls(
        &mut self,
        id: sessions::AppSessionId,
        model: &crate::protocol::Model,
        effort: Option<String>,
    ) -> Result<(), String> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        append_controls(&tx, id.get(), model, effort)?;
        tx.commit().map_err(|e| e.to_string())
    }

    pub fn create_draft_with_controls(
        &mut self,
        draft: &DraftSession,
        model: &crate::protocol::Model,
        effort: Option<String>,
    ) -> Result<sessions::AppSessionId, String> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        if let Some((id,available))=tx.query_row(
            "SELECT id,submitted=0 AND archived_at IS NULL AND locator IS NULL FROM sessions WHERE client_key=?1",
            [&draft.id],|row|Ok((row.get::<_,i64>(0)?,row.get::<_,bool>(1)?))
        ).optional().map_err(|e|e.to_string())? {
            if !available {return Err("This chat has already started.".into());}
            return sessions::AppSessionId::new(id).ok_or_else(||"Invalid draft identity".to_owned());
        }
        let id = save_draft(&tx, draft)?;
        append_controls(&tx, id, model, effort)?;
        let id = sessions::AppSessionId::new(id).ok_or("Invalid draft identity")?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(id)
    }

    pub fn load_session_control_selections(
        &self,
        harness: Backend,
        session: &Path,
    ) -> Result<Vec<SessionControlSelection>, String> {
        let locator = sessions::normalize_session_path(session);
        let id = self
            .connection
            .query_row(
                "SELECT id FROM sessions WHERE harness=?1 AND locator=?2",
                params![harness.as_str(), locator.to_string_lossy()],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        match id {
            Some(id) => self.load_app_session_controls(id),
            None => Ok(Vec::new()),
        }
    }

    pub fn load_app_session_controls(
        &self,
        id: i64,
    ) -> Result<Vec<SessionControlSelection>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT body FROM (
               SELECT body, ROW_NUMBER() OVER (
                 PARTITION BY json_extract(body,'$.control') ORDER BY t DESC,seq DESC
               ) AS rank FROM session_events
               WHERE session_id=?1
                 AND json_extract(body,'$.type')='session_control_selection'
             ) WHERE rank=1
             ORDER BY CASE json_extract(body,'$.control')
               WHEN 'model' THEN 0 WHEN 'effort' THEN 1 ELSE 2 END",
            )
            .map_err(|error| format!("prepare session selections: {error}"))?;
        let rows = statement
            .query_map([id], |row| row.get::<_, String>(0))
            .map_err(|error| format!("read session selections: {error}"))?;
        rows.map(|row| {
            let body = row.map_err(|error| format!("read session selection: {error}"))?;
            serde_json::from_str(&body)
                .map_err(|error| format!("decode session selection: {error}"))
        })
        .collect()
    }
}

fn append_controls(
    tx: &Transaction<'_>,
    id: i64,
    model: &crate::protocol::Model,
    effort: Option<String>,
) -> Result<(), String> {
    let now = u64_to_i64(now_ms());
    append_selection(
        tx,
        id,
        now,
        &SessionControlSelection::Model(Box::new(model.clone())),
    )?;
    append_selection(tx, id, now, &SessionControlSelection::Effort(effort))
}

fn append_selection(
    tx: &Transaction<'_>,
    id: i64,
    now: i64,
    selection: &SessionControlSelection,
) -> Result<(), String> {
    let mut body = serde_json::to_value(selection)
        .map_err(|error| format!("encode session selection: {error}"))?;
    body["type"] = "session_control_selection".into();
    tx.execute(
        "INSERT INTO session_events(session_id,seq,t,schema_version,body)
             SELECT ?1,COALESCE(MAX(seq),0)+1,?2,1,?3 FROM session_events WHERE session_id=?1",
        params![id, now, body.to_string()],
    )
    .map_err(|error| format!("save session selection: {error}"))?;
    Ok(())
}

#[cfg(test)]
#[path = "session_controls_tests.rs"]
mod tests;
