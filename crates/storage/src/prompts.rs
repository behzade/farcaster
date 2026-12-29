use std::collections::HashMap;

use super::*;
use crate::agents::{Backend, PromptOutcome};

#[cfg(test)]
#[path = "prompts_tests.rs"]
mod tests;

pub struct PromptSubmission<'a> {
    pub client_submission_id: Option<&'a str>,
    pub target: &'a str,
    pub harness: Backend,
    pub project: &'a Path,
    pub session: Option<&'a Path>,
    pub profile_id: Option<&'a str>,
    pub provisional_title: Option<&'a str>,
    pub mode: PromptMode,
    pub message: &'a str,
    pub display_message: Option<&'a str>,
    pub invocation: Option<&'a str>,
    pub images: &'a [PromptImage],
}

pub struct EnqueuedPrompt {
    pub outbox_id: i64,
    /// An existing submission owns this ID. Never dispatch it again.
    pub replay: Option<PromptOutcome>,
    pub app_session_id: sessions::AppSessionId,
    pub images: Vec<PromptImage>,
    pub bound_session: Option<sessions::SessionTarget>,
}

impl SharedStateStore {
    pub fn rejected_draft_prompt(
        &self,
        draft: &str,
        client_id: &str,
        session: &Path,
    ) -> Result<bool, String> {
        self.with_transcript_connection(|store| {
            let db = &store.connection;
            let id = db
                .query_row(
                    "SELECT id FROM sessions WHERE client_key=?1 AND locator=?2",
                    params![
                        draft,
                        sessions::normalize_session_path(session).to_string_lossy()
                    ],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|error| error.to_string())?;
            let Some(id) = id else { return Ok(false) };
            Ok(matches!(
                prior_submission(db, id, client_id)?,
                Some((_, PromptOutcome::RejectedBeforeAcceptance))
            ))
        })
    }

    pub fn prompt_submission_outcome(
        &self,
        session_id: i64,
        client_id: &str,
    ) -> Result<Option<PromptOutcome>, String> {
        self.with_transcript_connection(|store| {
            prior_submission(&store.connection, session_id, client_id)
                .map(|prior| prior.map(|(_, outcome)| outcome))
        })
    }

    /// Use the session ID from the transcript stamp or event head. Its path may
    /// change between reading the page and matching delivery receipts.
    pub fn transcript_client_submission_ids(
        &self,
        session_id: i64,
        receipt_ids: &[&str],
    ) -> Result<HashMap<String, String>, String> {
        if receipt_ids.is_empty() {
            return Ok(HashMap::new());
        }
        let ids = serde_json::to_string(receipt_ids).map_err(|error| error.to_string())?;
        self.with_transcript_connection(|store| {
            let mut statement = store
                .connection
                .prepare_cached(
                    // A dismissed send may have a dispatch and a receipt but no acceptance.
                    // Read only confirmed IDs. Never reconstruct its cancelled payload.
                    "WITH delivered(receipt) AS (
                        SELECT json_extract(body,'$.submissionId') FROM session_events
                         WHERE session_id=?1
                           AND json_extract(body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution')
                           AND json_extract(body,'$.type')='prompt_delivery_receipt'
                           AND json_extract(body,'$.submissionId') IN (SELECT value FROM json_each(?2))
                     )
                     SELECT receipt, json_extract(a.body,'$.clientSubmissionId')
                       FROM delivered CROSS JOIN session_events a
                      WHERE a.session_id=?1 AND json_extract(a.body,'$.type')='accepted_prompt'
                        AND CAST(json_extract(a.body,'$.submissionId') AS TEXT)=receipt
                        AND typeof(json_extract(a.body,'$.clientSubmissionId'))='text'
                     UNION ALL
                     SELECT receipt, json_extract(s.body,'$.clientSubmissionId')
                       FROM delivered CROSS JOIN session_events d
                       CROSS JOIN outbox o ON o.session_id=d.session_id AND o.id=json_extract(d.body,'$.outboxId')
                       CROSS JOIN session_events s ON s.session_id=o.session_id AND s.seq=o.submission_event_seq
                      WHERE d.session_id=?1 AND json_extract(d.body,'$.type')='prompt_dispatch'
                        AND json_extract(d.body,'$.submissionId')=receipt AND o.state='cancelled'
                        AND json_extract(s.body,'$.type')='prompt_submission'
                        AND typeof(json_extract(s.body,'$.clientSubmissionId'))='text'",
                )
                .map_err(|error| format!("prepare transcript submission IDs: {error}"))?;
            statement
                .query_map(params![session_id, ids], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
                .map_err(|error| format!("query transcript submission IDs: {error}"))?
                .collect::<rusqlite::Result<_>>()
                .map_err(|error| format!("read transcript submission IDs: {error}"))
        })
    }
}

// Admission alone isn't delivery. A receipt survives pruning of acked rows.
// Prefer positive delivery evidence if a pre-upgrade client already duplicated an ID.
// CROSS JOIN makes SQLite look up the client ID before visiting the outbox.
fn prior_submission(
    db: &Connection,
    session_id: i64,
    client_id: &str,
) -> Result<Option<(i64, PromptOutcome)>, String> {
    let legacy = client_id.split_once(':').map(|(key, _)| key);
    db.query_row(
        "SELECT o.id,
                CASE WHEN o.state='cancelled' AND o.error IS NULL THEN EXISTS(
                    SELECT 1 FROM session_events d CROSS JOIN session_events r
                     WHERE d.session_id=o.session_id AND json_extract(d.body,'$.type')='prompt_dispatch'
                       AND json_extract(d.body,'$.outboxId')=o.id
                       AND r.session_id=d.session_id
                       AND json_extract(r.body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution')
                       AND json_extract(r.body,'$.type')='prompt_delivery_receipt'
                       AND json_extract(r.body,'$.submissionId')=json_extract(d.body,'$.submissionId')
                ) ELSE o.state='acked' END AS delivered,
                o.state='cancelled' AND o.error IS 'rejected_before_acceptance' AS rejected
           FROM session_events e CROSS JOIN outbox o
             ON e.session_id=o.session_id AND e.seq=o.submission_event_seq
          WHERE e.session_id=?1 AND json_extract(e.body,'$.type')='prompt_submission'
            AND json_extract(e.body,'$.clientSubmissionId') IS NOT NULL
            AND json_extract(e.body,'$.clientSubmissionId') IN (?2,?3)
          UNION ALL
         SELECT json_extract(a.body,'$.outboxId'),
                EXISTS(SELECT 1 FROM session_events r
                        WHERE r.session_id=a.session_id
                          AND json_extract(r.body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution')
                          AND json_extract(r.body,'$.type')='prompt_delivery_receipt'
                          AND json_extract(r.body,'$.submissionId')=json_extract(a.body,'$.submissionId')),
                o.state IS 'cancelled' AND o.error IS 'rejected_before_acceptance'
           FROM session_events a
           LEFT JOIN outbox o ON o.session_id=a.session_id AND o.id=json_extract(a.body,'$.outboxId')
          WHERE a.session_id=?1 AND json_extract(a.body,'$.type')='accepted_prompt'
            AND json_extract(a.body,'$.clientSubmissionId') IS NOT NULL
            AND json_extract(a.body,'$.clientSubmissionId') IN (?2,?3)
          ORDER BY delivered DESC, rejected ASC, 1 DESC LIMIT 1",
        params![session_id, client_id, legacy],
        |row| {
            let outcome = if row.get::<_, bool>(1)? {
                PromptOutcome::Accepted
            } else if row.get::<_, bool>(2)? {
                PromptOutcome::RejectedBeforeAcceptance
            } else {
                PromptOutcome::DeliveryUnknown
            };
            Ok((row.get(0)?, outcome))
        },
    )
    .optional()
    .map_err(|error| format!("look up prompt submission: {error}"))
}

#[derive(Default)]
pub struct PromptHistoryOverlay {
    pub stamp: Option<TranscriptStamp>,
    pub accepted: Vec<serde_json::Value>,
    pub presentations: Vec<PromptPresentation>,
}

impl PromptHistoryOverlay {
    pub fn apply(self, messages: &mut Arc<Vec<serde_json::Value>>) {
        use serde_json::Value;
        if !self.accepted.is_empty() {
            let history_was_empty = messages.is_empty();
            let mut submission_ids = messages
                .iter()
                .filter_map(|message| message.get("submissionId").and_then(Value::as_str))
                .map(str::to_owned)
                .collect::<std::collections::HashSet<_>>();
            for message in self.accepted {
                let Some(id) = message.get("submissionId").and_then(Value::as_str) else {
                    if history_was_empty {
                        Arc::make_mut(messages).push(message);
                    }
                    continue;
                };
                if !history_was_empty
                    && message.get("deliveryTracked").and_then(Value::as_bool) != Some(true)
                {
                    continue;
                }
                if submission_ids.insert(id.to_owned()) {
                    Arc::make_mut(messages).push(message);
                }
            }
        }
        if !self.presentations.is_empty() {
            farcaster_conversation::annotate_prompt_presentations(
                Arc::make_mut(messages).as_mut_slice(),
                &self.presentations,
            );
        }
    }
}

fn unique_prompt_session(db: &Connection, session: &Path) -> Result<Option<i64>, String> {
    let locator = sessions::normalize_session_path(session);
    db.query_row(
        "SELECT min(id) FROM sessions WHERE locator=?1 HAVING count(*)=1",
        [locator.to_string_lossy()],
        |row| row.get(0),
    )
    .optional()
    .map_err(|error| format!("locate unambiguous session for prompt history: {error}"))
}

impl StateStore {
    pub(super) fn pending_prompt_target(
        &self,
        outbox_id: i64,
    ) -> Result<Option<sessions::SessionTarget>, String> {
        self.connection.query_row(
            "SELECT s.harness, s.locator, s.backend_id FROM outbox o JOIN sessions s ON s.id=o.session_id
              WHERE o.id=?1 AND o.state='pending'",
            [outbox_id],
            |row| {
                let harness = super::backend::get(row, 0)?;
                let path: Option<String> = row.get(1)?;
                let id: Option<String> = row.get(2)?;
                Ok(path.map(|path| sessions::SessionTarget {
                    harness,
                    path: sessions::normalize_session_path(Path::new(&path)),
                    id: id.unwrap_or(path),
                }))
            },
        ).map_err(|error| format!("resolve pending prompt {outbox_id}: {error}"))
    }

    pub(super) fn dismiss_prompt_receipt(
        &self,
        session_id: i64,
        receipt_id: &str,
    ) -> Result<(), String> {
        self.connection.execute(
            "INSERT INTO session_events(session_id,seq,t,schema_version,body)
             SELECT s.id, (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=s.id),
                    ?3,1,json_object('type','prompt_delivery_resolution','submissionId',?2,'status','cancelled')
               FROM sessions s WHERE s.id=?1
                AND NOT EXISTS (SELECT 1 FROM session_events e WHERE e.session_id=s.id
                  AND json_extract(e.body,'$.submissionId')=?2
                  AND json_extract(e.body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution'))",
            params![session_id, receipt_id, now_ms()],
        ).map_err(|error| format!("save pending message dismissal: {error}"))?;
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_prompt(
        &self,
        target: &str,
        harness: Backend,
        project: &Path,
        session: Option<&Path>,
        mode: PromptMode,
        message: &str,
        images: &[PromptImage],
    ) -> Result<i64, String> {
        self.enqueue_prompt_with_presentation(
            target, harness, project, session, mode, message, None, None, images,
        )
    }

    #[cfg(any(test, feature = "test-support"))]
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_prompt_with_presentation(
        &self,
        target: &str,
        harness: Backend,
        project: &Path,
        session: Option<&Path>,
        mode: PromptMode,
        message: &str,
        display_message: Option<&str>,
        invocation: Option<&str>,
        images: &[PromptImage],
    ) -> Result<i64, String> {
        self.insert_prompt(PromptSubmission {
            client_submission_id: None,
            target,
            harness,
            project,
            session,
            profile_id: None,
            provisional_title: None,
            mode,
            message,
            display_message,
            invocation,
            images,
        })
        .map(|prompt| prompt.outbox_id)
    }

    pub(super) fn insert_prompt(
        &self,
        submission: PromptSubmission<'_>,
    ) -> Result<EnqueuedPrompt, String> {
        let PromptSubmission {
            client_submission_id,
            target,
            mode,
            message,
            display_message,
            invocation,
            images,
            ..
        } = submission;
        let (images_json, images) = self.encode_prompt_images(images)?;
        let transaction =
            Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)
                .map_err(|error| format!("start prompt enqueue: {error}"))?;
        let (session_id, bound_session) = self.resolve_prompt_session(&transaction, &submission)?;
        super::session_operations::require_idle(&transaction, session_id)?;
        let app_session_id = sessions::AppSessionId::try_from(session_id)?;
        if let Some(client_id) = client_submission_id.filter(|id| id.starts_with("mobile-"))
            && let Some((outbox_id, outcome)) =
                prior_submission(&transaction, session_id, client_id)?
            && outcome != PromptOutcome::RejectedBeforeAcceptance
        {
            // Drop the transaction to undo any draft updates made during resolution.
            return Ok(EnqueuedPrompt {
                outbox_id,
                replay: Some(outcome),
                app_session_id,
                images: Vec::new(),
                bound_session,
            });
        }
        let created_ms = now_ms();
        let submission_event_seq = client_submission_id
            .map(|client_id| {
                transaction.query_row(
                    "INSERT INTO session_events(session_id,seq,t,schema_version,body)
                     SELECT ?1,COALESCE(MAX(seq),0)+1,?3,1,
                            json_object('type','prompt_submission','clientSubmissionId',?2)
                       FROM session_events WHERE session_id=?1
                     RETURNING seq",
                    params![session_id, client_id, created_ms],
                    |row| row.get::<_, i64>(0),
                )
            })
            .transpose()
            .map_err(|error| format!("save client prompt identity: {error}"))?;
        let inserted = transaction
            .execute(
                "INSERT INTO outbox(
                   session_id, mode, message, display_message, invocation, images_json,
                   provider, model, effort, service_tier, state, created_ms, submission_event_seq
                 ) SELECT s.id, ?2, ?3, ?4, ?5, ?6,
                          m.provider, m.model, m.effort, m.service_tier, ?7, ?8, ?9
                     FROM sessions s LEFT JOIN session_models m ON m.session_id=s.id
                    WHERE s.id=?1",
                params![
                    session_id,
                    prompt_mode(mode),
                    message,
                    display_message,
                    invocation,
                    images_json,
                    "pending",
                    created_ms,
                    submission_event_seq,
                ],
            )
            .map_err(|error| format!("queue prompt: {error}"))?;
        if inserted != 1 {
            return Err(format!(
                "session disappeared before queuing prompt for {target}"
            ));
        }
        let id = transaction.last_insert_rowid();
        transaction
            .commit()
            .map_err(|error| format!("commit prompt enqueue: {error}"))?;
        Ok(EnqueuedPrompt {
            outbox_id: id,
            replay: None,
            app_session_id,
            images,
            bound_session,
        })
    }

    fn resolve_prompt_session(
        &self,
        transaction: &Transaction<'_>,
        submission: &PromptSubmission<'_>,
    ) -> Result<(i64, Option<sessions::SessionTarget>), String> {
        let PromptSubmission {
            target,
            harness,
            session,
            profile_id,
            provisional_title,
            ..
        } = *submission;
        let draft = sessions::draft_id(target).filter(|key| !key.is_empty());
        if let Some(key) = draft {
            let project = sessions::normalize_session_path(submission.project);
            let row = transaction
                .query_row(
                    "SELECT s.id, s.locator, s.backend_id, CASE WHEN p.path=?2 THEN p.id END,
                        (s.submitted=0 AND s.locator IS NULL)
                        OR (p.path=?2 AND s.harness=?3 AND s.profile_id IS ?4)
                   FROM sessions s JOIN projects p ON p.id=s.project_id WHERE s.client_key=?1",
                    params![key, project.to_string_lossy(), harness.as_str(), profile_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)?,
                            row.get::<_, Option<String>>(1)?,
                            row.get::<_, Option<String>>(2)?,
                            row.get::<_, Option<i64>>(3)?,
                            row.get::<_, bool>(4)?,
                        ))
                    },
                )
                .optional()
                .map_err(|error| format!("resolve submitted draft {key}: {error}"))?;
            if let Some((id, path, native_id, matching_project_id, can_submit)) = row {
                if !can_submit {
                    return Err(format!(
                        "Draft {key} belongs to a different backend, profile, or project"
                    ));
                }
                let project_id = match matching_project_id {
                    Some(id) => id,
                    None => ensure_project(transaction, &project, u64_to_i64(now_ms()))?,
                };
                transaction
                    .execute(
                        "UPDATE sessions SET submitted=1, project_id=?2, harness=?3, profile_id=?4,
                            title=COALESCE(NULLIF(title,''),?5,'') WHERE id=?1",
                        params![
                            id,
                            project_id,
                            harness.as_str(),
                            profile_id,
                            provisional_title
                        ],
                    )
                    .map_err(|error| format!("save submitted draft {key}: {error}"))?;
                let bound_session = path.map(|path| sessions::SessionTarget {
                    harness,
                    path: sessions::normalize_session_path(Path::new(&path)),
                    id: native_id.unwrap_or(path),
                });
                return Ok((id, bound_session));
            }
        }
        let existing = if let Some(path) = session {
            self.session_id_for_target(&sessions::session_target(path), Some(path), Some(harness))?
        } else if draft.is_none() {
            self.session_id_for_target(target, None, Some(harness))?
        } else {
            None
        };
        let id = match existing {
            Some(id) => id,
            None => super::identity::create_target_session(transaction, submission)?,
        };
        Ok((id, None))
    }

    const QUEUED_PROMPTS: &str =
        "SELECT o.id, s.client_key, s.locator, s.harness, p.path, o.mode, o.message,
                o.display_message, o.invocation, o.images_json, s.backend_id
           FROM outbox o
           LEFT JOIN sessions s ON s.id = o.session_id
           LEFT JOIN projects p ON p.id = s.project_id
          WHERE o.state='pending'";

    /// Recover readable prompts at startup. Leave damaged rows pending for repair.
    pub fn queued_prompts(&self) -> Result<Vec<QueuedPrompt>, String> {
        // Only startup defers these rows. Live saved prompts must survive until commit.
        let mut statement = self
            .connection
            .prepare(&format!(
                "{} AND o.session_id NOT IN (
                    SELECT session_id FROM session_ops
                     WHERE state='pending' AND kind IN ('move','delete')
                ) ORDER BY o.id",
                Self::QUEUED_PROMPTS
            ))
            .map_err(|error| format!("prepare prompt queue: {error}"))?;
        let mut rows = statement
            .query([])
            .map_err(|error| format!("query prompt queue: {error}"))?;
        let mut prompts = Vec::new();
        while let Some(row) = rows
            .next()
            .map_err(|error| format!("read prompt queue: {error}"))?
        {
            let id = row
                .get(0)
                .map_err(|error| format!("read outbox ID: {error}"))?;
            match self.decode_queued_prompt(id, row) {
                Ok(prompt) => prompts.push(prompt),
                Err(error) => log::error!("Skip damaged pending prompt {id}: {error}"),
            }
        }
        Ok(prompts)
    }

    pub fn queued_prompt(&self, id: i64) -> Result<Option<QueuedPrompt>, String> {
        self.connection
            .query_row(
                &format!("{} AND o.id=?1", Self::QUEUED_PROMPTS),
                [id],
                |row| self.decode_queued_prompt(id, row),
            )
            .optional()
            .map_err(|error| format!("read pending prompt {id}: {error}"))
    }

    pub fn pending_outbox_ids(&self, ids: &[i64]) -> Result<HashSet<i64>, String> {
        let ids = serde_json::to_string(ids).map_err(|error| error.to_string())?;
        let mut statement = self
            .connection
            .prepare_cached(
                "SELECT id FROM outbox
                  WHERE id IN (SELECT value FROM json_each(?1)) AND state='pending'",
            )
            .map_err(|error| format!("prepare pending outbox IDs: {error}"))?;
        statement
            .query_map([ids], |row| row.get(0))
            .map_err(|error| format!("query pending outbox IDs: {error}"))?
            .collect::<rusqlite::Result<_>>()
            .map_err(|error| format!("read pending outbox IDs: {error}"))
    }

    pub fn record_prompt_dispatch(&self, outbox_id: i64, receipt_id: &str) -> Result<(), String> {
        self.connection.execute(
            "INSERT INTO session_events(session_id,seq,t,schema_version,body)
             SELECT o.session_id,
                    (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=o.session_id),
                    ?3,1,json_object('type','prompt_dispatch','outboxId',o.id,'submissionId',?2)
               FROM outbox o WHERE o.id=?1 AND o.state='pending'",
            params![outbox_id, receipt_id, now_ms()],
        ).map_err(|error| format!("save prompt dispatch {outbox_id}: {error}"))?;
        Ok(())
    }

    // Dismissing an uncertain send is not proof that the backend rejected it.
    pub fn reject_queued_prompt(&self, id: i64) -> Result<(), String> {
        self.connection
            .execute(
                "UPDATE outbox SET state='cancelled', error=CASE WHEN EXISTS(
                    SELECT 1 FROM session_events e
                     WHERE e.session_id=outbox.session_id AND e.seq=outbox.submission_event_seq
                       AND json_extract(e.body,'$.type')='prompt_submission'
                       AND json_extract(e.body,'$.clientSubmissionId') GLOB 'mobile-*'
                 ) THEN 'rejected_before_acceptance' END
                  WHERE id=?1 AND state='pending'",
                [id],
            )
            .map_err(|error| format!("mark rejected prompt {id}: {error}"))?;
        Ok(())
    }

    pub fn cancel_queued_prompts(&self, ids: &[i64]) -> Result<(), String> {
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|error| format!("start queued prompt cancellation: {error}"))?;
        for &id in ids {
            transaction
                .execute(
                    "UPDATE outbox
                        SET state='cancelled', error=NULL
                      WHERE id=?1 AND state='pending'",
                    [id],
                )
                .map_err(|error| format!("cancel queued prompt {id}: {error}"))?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit queued prompt cancellation: {error}"))
    }

    fn decode_queued_prompt(
        &self,
        id: i64,
        row: &rusqlite::Row<'_>,
    ) -> rusqlite::Result<QueuedPrompt> {
        let mode = row.get::<_, String>(5)?;
        let images_json = row.get::<_, String>(9)?;
        let images = self.decode_prompt_images(&images_json).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                9,
                rusqlite::types::Type::Text,
                Box::new(std::io::Error::other(error)),
            )
        })?;
        let client_key = row.get::<_, Option<String>>(1)?;
        let locator = row.get::<_, Option<String>>(2)?;
        let project = row.get::<_, String>(4)?;
        let target = target_for_session(client_key.as_deref(), locator.as_deref())?;
        Ok(QueuedPrompt {
            id,
            submission_id: None,
            target,
            harness: super::backend::get(row, 3)?,
            project: crate::sessions::normalize_session_path(Path::new(&project)),
            backend_session_id: row.get(10)?,
            session: locator
                .map(PathBuf::from)
                .map(|path| crate::sessions::normalize_session_path(&path)),
            mode: parse_prompt_mode(&mode),
            message: row.get(6)?,
            display_message: row.get(7)?,
            invocation: row.get(8)?,
            images,
        })
    }

    pub fn prompt_presentations(&self, session: &Path) -> Result<Vec<PromptPresentation>, String> {
        self.presentations_for_id(unique_prompt_session(&self.connection, session)?)
    }

    fn presentations_for_id(
        &self,
        session_id: Option<i64>,
    ) -> Result<Vec<PromptPresentation>, String> {
        let mut statement = self
            .connection
            .prepare(
                // Before presentation events carried an id, the delivery transaction
                // wrote its receipt in the following slot. Verify its outbox payload
                // before using that relationship for older databases.
                "SELECT e.body, COALESCE(json_extract(e.body,'$.submissionId'), (
                    SELECT json_extract(r.body,'$.submissionId')
                    FROM session_events r JOIN session_events a ON a.session_id=e.session_id
                      AND json_extract(a.body,'$.type')='accepted_prompt'
                      AND json_extract(a.body,'$.submissionId')=json_extract(r.body,'$.submissionId')
                    JOIN outbox o ON o.id=json_extract(a.body,'$.outboxId') AND o.session_id=e.session_id
                    WHERE r.session_id=e.session_id AND r.seq=e.seq+1
                      AND json_extract(r.body,'$.type')='prompt_delivery_receipt'
                      AND o.message=json_extract(e.body,'$.resolved')
                      AND o.display_message=json_extract(e.body,'$.display')
                      AND o.invocation=json_extract(e.body,'$.invocation')
                )) FROM session_events e
                  WHERE e.session_id=?1 AND json_extract(e.body, '$.type')='prompt_presentation'
                  ORDER BY e.seq",
            )
            .map_err(|error| format!("prepare prompt presentations: {error}"))?;
        statement
            .query_map([session_id], |row| {
                let body = row.get::<_, String>(0)?;
                let value: serde_json::Value = serde_json::from_str(&body).map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(
                        0,
                        rusqlite::types::Type::Text,
                        Box::new(error),
                    )
                })?;
                Ok(PromptPresentation {
                    submission_id: row.get(1)?,
                    resolved_message: value
                        .get("resolved")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    display_message: value
                        .get("display")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                    invocation: value
                        .get("invocation")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or_default()
                        .to_owned(),
                })
            })
            .map_err(|error| format!("query prompt presentations: {error}"))?
            .map(|row| row.map_err(|error| format!("decode prompt presentation: {error}")))
            .collect()
    }

    pub fn can_display_history_tail(&self, session: &Path) -> Result<bool, String> {
        self.can_display_tail_for_id(unique_prompt_session(&self.connection, session)?)
    }

    pub(super) fn can_display_tail_for_id(&self, session_id: Option<i64>) -> Result<bool, String> {
        let has_presentation = self
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM session_events WHERE session_id=?1
             AND json_extract(body,'$.type')='prompt_presentation')",
                [session_id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| error.to_string())?;
        Ok(!has_presentation && !self.has_unresolved_delivery(session_id)?)
    }

    pub(super) fn has_unresolved_delivery(&self, session_id: Option<i64>) -> Result<bool, String> {
        self.connection.query_row(
            "SELECT EXISTS (
                SELECT 1 FROM session_events e WHERE e.session_id=?1
                AND json_extract(e.body,'$.type')='accepted_prompt'
                AND json_extract(e.body,'$.deliveryTracked')=1
                AND COALESCE(json_extract(e.body,'$.deliveryStatus'),'accepted')='accepted'
                AND NOT EXISTS (
                    SELECT 1 FROM session_events r WHERE r.session_id=e.session_id
                    AND json_extract(r.body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution')
                    AND json_extract(r.body,'$.submissionId')=json_extract(e.body,'$.submissionId')
                )
            )",
            [session_id], |row| row.get(0)
        ).map_err(|error| format!("check local prompt delivery: {error}"))
    }

    pub(super) fn annotate_viewport(
        &self,
        id: i64,
        start: usize,
        messages: &mut Vec<serde_json::Value>,
    ) -> Result<(), Box<dyn std::error::Error>> {
        use farcaster_conversation::{annotate_prompt_presentations, matches_unlinked_prompt};
        let presentations = self.presentations_for_id(Some(id))?;
        if presentations.is_empty() {
            return Ok(());
        }
        if start == 0 {
            annotate_prompt_presentations(messages, &presentations);
            return Ok(());
        }

        let mut trim = 0;
        let mut page = Vec::new();
        let mut locate = self.connection.prepare_cached(
            "SELECT max(ordinal) FROM transcript_messages INDEXED BY transcript_submission
             WHERE session_id=?1 AND submission_id=?2 AND user_message=1",
        )?;
        for presentation in presentations {
            let ordinal: Option<usize> =
                locate.query_row(params![id, presentation.submission_id], |row| row.get(0))?;
            let Some(ordinal) = ordinal else {
                // A missing prefix makes text matches ambiguous. Keep the rows
                // after the last prompt this label could describe.
                if let Some(last) = messages[trim..].iter().rposition(|message| {
                    matches_unlinked_prompt(message, &presentation.resolved_message)
                }) {
                    trim += last + 1;
                }
                continue;
            };
            if ordinal >= start {
                page.push(presentation);
            }
        }
        annotate_prompt_presentations(messages, &page);
        messages.drain(..trim);
        Ok(())
    }

    pub fn accepted_prompt_history(
        &self,
        session: &Path,
    ) -> Result<Vec<serde_json::Value>, String> {
        self.accepted_history_for_id(unique_prompt_session(&self.connection, session)?)
    }

    fn accepted_history_for_id(
        &self,
        session_id: Option<i64>,
    ) -> Result<Vec<serde_json::Value>, String> {
        #[derive(serde::Deserialize)]
        struct AcceptedPrompt {
            #[serde(rename = "submissionId", default)]
            submission_id: Option<String>,
            #[serde(rename = "deliveryStatus", default)]
            delivery_status: Option<String>,
            #[serde(rename = "promptMode", default)]
            prompt_mode: Option<String>,
            #[serde(rename = "deliveryTracked", default)]
            delivery_tracked: bool,
            message: String,
            images: Vec<super::images::StoredImage>,
        }

        let mut statement = self
            .connection
            .prepare(
                "SELECT e.body FROM session_events e
                  WHERE e.session_id=?1 AND json_extract(e.body,'$.type')='accepted_prompt'
                    AND COALESCE(json_extract(e.body,'$.deliveryStatus'),'accepted')='accepted'
                     AND NOT EXISTS (
                        SELECT 1 FROM session_events resolution
                         WHERE resolution.session_id=e.session_id
                           AND json_extract(resolution.body,'$.type') IN
                               ('prompt_delivery_receipt','prompt_delivery_resolution')
                           AND json_extract(resolution.body,'$.submissionId')=
                               json_extract(e.body,'$.submissionId')
                     )
                  ORDER BY e.seq",
            )
            .map_err(|error| format!("read accepted prompts: {error}"))?;
        let rows = statement
            .query_map([session_id], |row| row.get::<_, String>(0))
            .map_err(|error| format!("query accepted prompts: {error}"))?;
        rows.map(|row| {
            let body = row.map_err(|error| error.to_string())?;
            let prompt: AcceptedPrompt = serde_json::from_str(&body)
                .map_err(|error| format!("decode accepted prompt: {error}"))?;
            let mut content = vec![serde_json::json!({"type":"text", "text":prompt.message})];
            for image in prompt.images {
                let image = self.decode_prompt_image(image)?.into_inline()?;
                content.push(serde_json::json!({
                    "type": "image",
                    "data": image.data,
                    "mimeType": image.mime_type,
                }));
            }
            let mut history = serde_json::json!({"role":"user", "content":content});
            if let Some(submission_id) = prompt.submission_id {
                history["submissionId"] = submission_id.into();
                history["deliveryStatus"] = prompt
                    .delivery_status
                    .unwrap_or_else(|| "accepted".into())
                    .into();
            }
            if let Some(prompt_mode) = prompt.prompt_mode {
                history["queued"] = (prompt_mode != "normal").into();
                history["promptMode"] = prompt_mode.into();
            }
            history["deliveryTracked"] = prompt.delivery_tracked.into();
            Ok(history)
        })
        .collect()
    }

    pub fn reconcile_prompt_deliveries(
        &mut self,
        session: &Path,
        evidence: &crate::sessions::PromptDeliveryReconciliation,
    ) -> Result<(), String> {
        let id = unique_prompt_session(&self.connection, session)?;
        self.reconcile_deliveries_for_id(id, evidence)
    }

    pub(super) fn transcript_prompt_overlay(
        &mut self,
        session: TranscriptSession<'_>,
        evidence: Option<&sessions::PromptDeliveryReconciliation>,
    ) -> Result<PromptHistoryOverlay, String> {
        let id = session.find(&self.connection).map_err(|e| e.to_string())?;
        if let Some(evidence) = evidence {
            self.reconcile_deliveries_for_id(id, evidence)?;
        }
        let _read = self
            .connection
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        let mut overlay = self.prompt_overlay_for_id(id)?;
        overlay.stamp = match id {
            Some(id) => self
                .transcript_stamp_for_id(id)
                .map_err(|e| e.to_string())?,
            None => None,
        };
        Ok(overlay)
    }

    pub(super) fn prompt_overlay_for_id(
        &self,
        id: Option<i64>,
    ) -> Result<PromptHistoryOverlay, String> {
        Ok(PromptHistoryOverlay {
            stamp: None,
            accepted: self.accepted_history_for_id(id)?,
            presentations: self.presentations_for_id(id)?,
        })
    }

    fn reconcile_deliveries_for_id(
        &mut self,
        session_id: Option<i64>,
        evidence: &sessions::PromptDeliveryReconciliation,
    ) -> Result<(), String> {
        let Some(session_id) = session_id else {
            return Ok(());
        };
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start prompt delivery reconciliation: {error}"))?;
        let unresolved = {
            let mut statement = transaction
                .prepare(
                    "SELECT DISTINCT json_extract(e.body,'$.submissionId')
                       FROM session_events e
                      WHERE e.session_id=?1
                        AND json_extract(e.body,'$.type')='accepted_prompt'
                        AND COALESCE(json_extract(e.body,'$.deliveryStatus'),'accepted')='accepted'
                        AND json_extract(e.body,'$.submissionId') IS NOT NULL
                        AND NOT EXISTS (
                            SELECT 1 FROM session_events resolution
                             WHERE resolution.session_id=e.session_id
                               AND json_extract(resolution.body,'$.type') IN
                                   ('prompt_delivery_receipt','prompt_delivery_resolution')
                               AND json_extract(resolution.body,'$.submissionId')=
                                   json_extract(e.body,'$.submissionId')
                        )",
                )
                .map_err(|error| format!("read unresolved prompt deliveries: {error}"))?;
            statement
                .query_map([session_id], |row| row.get::<_, String>(0))
                .map_err(|error| format!("query unresolved prompt deliveries: {error}"))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|error| format!("decode unresolved prompt delivery: {error}"))?
        };
        let delivered = evidence
            .delivered
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        let pending = evidence
            .pending
            .iter()
            .map(String::as_str)
            .collect::<HashSet<_>>();
        if !delivered.is_empty() {
            // Resolve all dispatches from this history page in one indexed lookup.
            let ids = serde_json::to_string(&evidence.delivered).map_err(|e| e.to_string())?;
            let mut query = transaction
                .prepare_cached(
                    "SELECT o.id,json_extract(e.body,'$.submissionId')
                   FROM session_events e CROSS JOIN outbox o
                     ON o.id=json_extract(e.body,'$.outboxId') AND o.session_id=e.session_id
                  WHERE e.session_id=?1 AND json_extract(e.body,'$.type')='prompt_dispatch'
                    AND json_extract(e.body,'$.submissionId') IN (SELECT value FROM json_each(?2))
                    AND o.state IN ('pending','cancelled')",
                )
                .map_err(|e| format!("find native prompt deliveries: {e}"))?;
            let matches = query
                .query_map(params![session_id, ids], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
                .map_err(|e| format!("read native prompt deliveries: {e}"))?;
            for (id, receipt) in matches {
                apply_prompt_delivery(&transaction, id, None, &receipt, true, true)?;
            }
        }
        for submission_id in unresolved {
            let (event_type, status) = if delivered.contains(submission_id.as_str()) {
                ("prompt_delivery_receipt", "delivered")
            } else if pending.contains(submission_id.as_str()) {
                continue;
            } else if evidence.absence_is_not_delivered {
                ("prompt_delivery_resolution", "not_delivered")
            } else {
                continue;
            };
            transaction
                .execute(
                    "INSERT INTO session_events(session_id,seq,t,schema_version,body)
                     SELECT ?1,
                            (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=?1),
                            ?2,1,
                            json_object('type',?3,'submissionId',?4,'status',?5)
                      WHERE NOT EXISTS (
                        SELECT 1 FROM session_events WHERE session_id=?1
                          AND json_extract(body,'$.submissionId')=?4
                          AND json_extract(body,'$.type') IN
                              ('prompt_delivery_receipt','prompt_delivery_resolution')
                      )",
                    params![session_id, now_ms(), event_type, submission_id, status],
                )
                .map_err(|error| {
                    format!("save prompt delivery resolution {submission_id}: {error}")
                })?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit prompt delivery reconciliation: {error}"))
    }

    pub fn record_prompt_acceptance(
        &mut self,
        id: i64,
        target: &str,
        session: Option<&Path>,
        receipt_id: &str,
        delivery_tracked: bool,
    ) -> Result<(), String> {
        self.record_prompt_delivery(id, target, session, receipt_id, delivery_tracked, false)
    }

    pub fn complete_delivered_prompt(
        &mut self,
        id: i64,
        target: &str,
        session: Option<&Path>,
        receipt_id: &str,
        delivery_tracked: bool,
    ) -> Result<(), String> {
        self.record_prompt_delivery(id, target, session, receipt_id, delivery_tracked, true)
    }

    fn record_prompt_delivery(
        &mut self,
        id: i64,
        _target: &str,
        session: Option<&Path>,
        receipt_id: &str,
        delivery_tracked: bool,
        delivered: bool,
    ) -> Result<(), String> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start prompt delivery record {id}: {error}"))?;
        apply_prompt_delivery(
            &transaction,
            id,
            session,
            receipt_id,
            delivery_tracked,
            delivered,
        )?;
        transaction
            .commit()
            .map_err(|error| format!("commit prompt delivery record {id}: {error}"))
    }

    pub fn record_prompt_receipt_delivered(
        &mut self,
        receipt_id: &str,
        outbox_id: Option<i64>,
    ) -> Result<(), String> {
        if receipt_id.is_empty() {
            return Ok(());
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|error| format!("start prompt delivery receipt: {error}"))?;
        let outbox_id = match outbox_id {
            Some(id) => Some(id),
            None => transaction
                .query_row(
                    "SELECT min(json_extract(body,'$.outboxId')) FROM session_events
                  WHERE json_extract(body,'$.submissionId')=?1
                    AND json_extract(body,'$.type') IN ('prompt_dispatch','accepted_prompt')
                    AND json_extract(body,'$.outboxId') IS NOT NULL
                  HAVING COUNT(DISTINCT json_extract(body,'$.outboxId'))=1",
                    [receipt_id],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|error| {
                    format!("find outbox for delivery receipt {receipt_id}: {error}")
                })?,
        };
        if let Some(id) = outbox_id
            && apply_prompt_delivery(&transaction, id, None, receipt_id, true, true)?
        {
            return transaction
                .commit()
                .map_err(|error| format!("commit prompt delivery receipt {receipt_id}: {error}"));
        }
        // Receipts can arrive after dismissal or outbox pruning.
        let session_id = transaction
            .query_row(
                "SELECT session_id FROM outbox WHERE id=?2
                 UNION ALL
                 SELECT min(session_id) FROM session_events
                  WHERE json_extract(body,'$.type')='accepted_prompt'
                    AND json_extract(body,'$.submissionId')=?1
                    AND (?2 IS NULL OR json_extract(body,'$.outboxId')=?2)
                 HAVING count(DISTINCT session_id)=1",
                rusqlite::params![receipt_id, outbox_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| format!("locate prompt delivery receipt {receipt_id}: {error}"))?;
        let Some(session_id) = session_id else {
            return transaction
                .commit()
                .map_err(|error| format!("finish unmatched prompt delivery receipt: {error}"));
        };
        save_delivery_receipt(&transaction, session_id, receipt_id)?;
        transaction
            .commit()
            .map_err(|error| format!("commit prompt delivery receipt {receipt_id}: {error}"))
    }

    pub fn begin_prompt(&self, id: i64) -> Result<(), String> {
        let pending = self
            .connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM outbox o WHERE o.id=?1 AND o.state='pending'
                   AND NOT EXISTS(SELECT 1 FROM session_ops WHERE session_id=o.session_id
                                  AND state='pending' AND kind IN ('move','delete')))",
                [id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| format!("check queued prompt {id}: {error}"))?;
        if pending {
            Ok(())
        } else {
            Err(format!("queued prompt {id} is no longer ready to send"))
        }
    }
}

fn save_delivery_receipt(
    transaction: &Transaction<'_>,
    session_id: i64,
    receipt_id: &str,
) -> Result<(), String> {
    transaction.execute(
        "INSERT INTO session_events(session_id, seq, t, schema_version, body)
         SELECT ?1,
                (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=?1),
                ?2, 1,
                json_object('type','prompt_delivery_receipt','submissionId',?3)
          WHERE NOT EXISTS (
              SELECT 1 FROM session_events
               WHERE session_id=?1
                 AND json_extract(body,'$.type') IN ('prompt_delivery_receipt','prompt_delivery_resolution')
                 AND json_extract(body,'$.type')='prompt_delivery_receipt'
                 AND json_extract(body,'$.submissionId')=?3
          )",
        params![session_id, now_ms(), receipt_id],
    ).map_err(|error| format!("save prompt delivery receipt {receipt_id}: {error}"))?;
    Ok(())
}

// Returns whether this transaction applied the change to a live outbox row.
fn apply_prompt_delivery(
    transaction: &Transaction<'_>,
    id: i64,
    session: Option<&Path>,
    receipt_id: &str,
    delivery_tracked: bool,
    delivered: bool,
) -> Result<bool, String> {
    // A real delivery receipt overrides a mobile rejection, even if the
    // backend skipped admission. Manual dismissal keeps the payload cancelled.
    let queued = transaction
        .query_row(
            "SELECT s.client_key, s.id, o.state='cancelled' AND o.error IS NOT 'rejected_before_acceptance'
               FROM outbox o JOIN sessions s ON s.id=o.session_id
              WHERE o.id=?1 AND (o.state='pending' OR (?2 AND o.state='cancelled'))",
            params![id, delivered],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?, row.get::<_, bool>(2)?)),
        )
        .optional()
        .map_err(|error| format!("identify queued prompt {id}: {error}"))?;
    let Some((draft_id, original_session, dismissed)) = queued else {
        return Ok(false);
    };
    if dismissed {
        save_delivery_receipt(transaction, original_session, receipt_id)?;
        return Ok(true);
    }
    if let Some(draft_id) = draft_id
        && let Some(session) = session
    {
        let session = crate::sessions::normalize_session_path(session);
        bind_locator(transaction, &draft_id, &session)
            .map_err(|error| format!("associate queued prompt {id} with its session: {error}"))?;
    }
    let session_id = transaction
        .query_row(
            "UPDATE sessions SET submitted=1 WHERE id=(SELECT session_id FROM outbox WHERE id=?1) RETURNING id",
            [id],
            |row| row.get::<_, i64>(0),
        )
        .map_err(|error| format!("record prompt acceptance: {error}"))?;
    transaction.execute(
            "INSERT INTO session_events(session_id, seq, t, schema_version, body)
             SELECT o.session_id,
                    (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=o.session_id),
                    o.created_ms, 1,
                    json_object('type','accepted_prompt','submissionId',?2,'outboxId',o.id,
                                'clientSubmissionId',json_extract(submission.body,'$.clientSubmissionId'),
                                'deliveryStatus','accepted',
                                'deliveryTracked',json(CASE WHEN ?3 THEN 'true' ELSE 'false' END),
                                'promptMode',o.mode,'message',o.message,
                                'images',json(o.images_json))
               FROM outbox o LEFT JOIN session_events submission
                 ON submission.session_id=o.session_id AND submission.seq=o.submission_event_seq
                 AND json_extract(submission.body,'$.type')='prompt_submission'
              WHERE o.id=?1
                AND NOT EXISTS (
                    SELECT 1 FROM session_events e
                     WHERE e.session_id=o.session_id
                       AND json_extract(e.body,'$.type')='accepted_prompt'
                       AND json_extract(e.body,'$.submissionId')=?2
                )",
            rusqlite::params![id, receipt_id, delivery_tracked],
        ).map_err(|error| format!("save accepted prompt {id}: {error}"))?;
    if delivered {
        transaction.execute(
                "INSERT INTO session_events(session_id, seq, t, schema_version, body)
                 SELECT o.session_id,
                        (SELECT COALESCE(MAX(seq),0)+1 FROM session_events WHERE session_id=o.session_id),
                        o.created_ms, 1,
                        json_object('type','prompt_presentation','submissionId',?2,'resolved',o.message,
                                    'display',o.display_message,'invocation',o.invocation)
                   FROM outbox o
                  WHERE o.id=?1 AND o.display_message IS NOT NULL AND o.invocation IS NOT NULL",
                params![id, receipt_id],
            ).map_err(|error| format!("save prompt presentation {id}: {error}"))?;
        save_delivery_receipt(transaction, session_id, receipt_id)?;
        transaction
            .execute(
                "UPDATE outbox SET state='acked', error=NULL WHERE id=?1",
                [id],
            )
            .map_err(|error| format!("complete delivered prompt {id}: {error}"))?;
    }
    Ok(true)
}
