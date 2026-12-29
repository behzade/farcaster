CREATE INDEX IF NOT EXISTS outbox_pending ON outbox(id) WHERE state='pending';
CREATE INDEX IF NOT EXISTS session_latest_metrics ON session_events(session_id,t DESC,seq DESC)
  WHERE json_extract(body,'$.type')='session_metrics';
CREATE INDEX IF NOT EXISTS session_latest_control
  ON session_events(session_id,json_extract(body,'$.control'),t DESC,seq DESC)
  WHERE json_extract(body,'$.type')='session_control_selection';

-- Match a mobile retry to its original outbox row or a retained acceptance event.
CREATE INDEX IF NOT EXISTS client_prompt_submission
  ON session_events(session_id,json_extract(body,'$.clientSubmissionId'),seq)
  WHERE json_extract(body,'$.type')='prompt_submission' AND json_extract(body,'$.clientSubmissionId') IS NOT NULL;
CREATE INDEX IF NOT EXISTS outbox_submission ON outbox(session_id,submission_event_seq)
  WHERE submission_event_seq IS NOT NULL;
CREATE INDEX IF NOT EXISTS client_accepted_prompt
  ON session_events(session_id,json_extract(body,'$.clientSubmissionId'))
  WHERE json_extract(body,'$.type')='accepted_prompt' AND json_extract(body,'$.clientSubmissionId') IS NOT NULL;

CREATE UNIQUE INDEX IF NOT EXISTS pending_session_operation ON session_ops(session_id)
  WHERE state='pending' AND kind IN ('move','delete');
