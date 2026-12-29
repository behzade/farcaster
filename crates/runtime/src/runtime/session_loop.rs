use super::*;
use crate::agents::Backend;

pub(super) enum SessionRole {
    Catalog(Option<Vec<SessionSummary>>),
    Chat(Option<Backend>),
}

pub(super) fn run(
    project: PathBuf,
    process_command: AgentLaunchConfig,
    command_rx: mpsc::Receiver<RuntimeCommand>,
    signal_rx: mpsc::Receiver<RuntimeSignal>,
    event_tx: SessionEventSender,
    role: SessionRole,
    host: Arc<dyn RuntimeHost>,
) -> Result<(), String> {
    let harness = match &role {
        SessionRole::Catalog(_) => None,
        SessionRole::Chat(harness) => *harness,
    };
    let (history_tx, history_rx) = mpsc::channel();
    let (state, state_error) = match host.state_store() {
        Ok(state) => (Some(state), None),
        Err(error) => (None, Some(error)),
    };
    let mut owner = RuntimeOwner {
        host,
        review_projection: Default::default(),
        project: project.clone(),
        harness,
        session_id: None,
        process_command,
        process: None,
        idle_retirement: Default::default(),
        live_transcript: None,
        snapshot: RuntimeSnapshot {
            status: "Done".into(),
            project,
            harness,
            auto_retry: true,
            ..RuntimeSnapshot::default()
        },
        owns_session_catalog: matches!(role, SessionRole::Catalog(_)),
        session_generation: 0,
        process_generation: 0,
        retired_prompts: HashMap::new(),
        pending_prompt: None,
        pending_queued_prompts: HashMap::new(),
        title_generation: SessionTitleGeneration::default(),
        event_tx,
        history_tx,
        history_generation: 0,
        history_selection_generation: None,
        document_refresh_generation: None,
        pending_document_refresh: None,
        active_session: None,
        unbound_prompt_draft: None,
        forked_from: None,
        parked_snapshot: None,
        queued_prompts: VecDeque::new(),
        saved_prompts: VecDeque::new(),
        backend_activity: Default::default(),
        normal_prompt_in_flight: false,
        pending_session_controls: PendingSessionControls::default(),
        access_mode_changes: AccessModeChangeState::default(),
        startup_state_loaded: false,
        startup_history_loaded: false,
        resumed_usage_pending: false,
        state,
        session_query: String::new(),
    };
    if let Some(error) = state_error {
        conversation_mut(&mut owner.snapshot).push_local_error("State unavailable", error);
    }
    if let SessionRole::Catalog(initial) = role {
        owner.publish_cached_sessions(initial);
    }
    let _review_updates = crate::reviews::delivery::subscribe();
    let mut review_revision = crate::reviews::delivery::revision();
    owner.publish();
    let mut running = true;
    let mut pending_command = None;
    let mut stream_publish_due = None;
    while running {
        let revision = crate::reviews::delivery::revision();
        if revision != review_revision {
            review_revision = revision;
            owner.publish();
        }
        while let Ok(result) = history_rx.try_recv() {
            owner.apply_history_update(result);
        }
        while let Ok(result) = owner.title_generation.receiver.try_recv() {
            owner.apply_generated_session_title(result);
        }
        let mut immediate_snapshot_change = false;
        while let Some(item) = owner.process.as_mut().and_then(|process| process.poll()) {
            match owner.apply_process_item(item) {
                SnapshotChange::None => {}
                SnapshotChange::Streaming => {
                    let coalesced = stream_publish_due.is_some();
                    owner.host.count_stream_event(coalesced);
                    if !coalesced {
                        stream_publish_due = Some(Instant::now() + STREAM_PUBLISH_INTERVAL);
                    }
                }
                SnapshotChange::Immediate => immediate_snapshot_change = true,
            }
        }
        owner.publish_child_inputs();
        owner.apply_queued_access_mode_change();
        owner.send_resumed_commands();
        if immediate_snapshot_change
            || stream_publish_due.is_some_and(|deadline| Instant::now() >= deadline)
        {
            owner.publish();
            stream_publish_due = None;
        }
        let now = Instant::now();
        let access_mode_change_due = owner
            .access_mode_change_ready()
            .then(|| owner.access_mode_changes.next_deadline())
            .flatten();
        owner.poll_idle_retirement(now, false);
        if owner
            .live_transcript
            .as_ref()
            .and_then(live_transcript::LiveTranscript::deadline)
            .is_some_and(|when| now >= when)
        {
            owner.flush_live_transcript();
        }
        let next_deadline = [
            stream_publish_due,
            access_mode_change_due,
            owner
                .live_transcript
                .as_ref()
                .and_then(live_transcript::LiveTranscript::deadline),
        ]
        .into_iter()
        .flatten()
        .min();
        match super::command_queue::receive_command(&command_rx, &mut pending_command) {
            Ok(RuntimeCommand::Shutdown) => running = false,
            Ok(command) => owner.apply_command(command),
            Err(mpsc::TryRecvError::Empty) => {
                for signal in signal_rx.try_iter() {
                    owner.apply_signal(signal);
                }
                match next_deadline {
                    Some(deadline) => thread::park_timeout(deadline.saturating_duration_since(now)),
                    None => thread::park(),
                }
            }
            Err(mpsc::TryRecvError::Disconnected) => running = false,
        }
    }
    owner.reject_renames("Session stopped before the rename finished");
    owner.flush_live_transcript();
    let close_result = close_process(
        owner
            .process
            .take()
            .or_else(|| owner.idle_retirement.closing.take()),
    );
    let _ = owner.event_tx.send(RuntimeEvent::Stopped);
    close_result
}

fn close_process(process: Option<Box<dyn SessionTransport>>) -> Result<(), String> {
    process.map_or(Ok(()), |mut process| process.close())
}

#[cfg(test)]
#[path = "session_loop_tests.rs"]
mod tests;
