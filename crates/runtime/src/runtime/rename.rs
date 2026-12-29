use super::*;

pub(super) const CHANGED: &str = "The session changed before it could be renamed";

impl RuntimeOwner {
    fn check_rename_target(&self, row: &SessionSummary) -> Result<(), String> {
        if !agents::supports_session_rename(row.harness) {
            return Err("This backend does not support renaming sessions".into());
        }
        let state = self
            .state
            .as_ref()
            .ok_or("Session database is unavailable")?;
        state.with(|store| store.validate_session_rename(row))
    }

    pub(super) fn rename_session(&mut self, request: RenameRequest) {
        if self.owns_session_catalog {
            let result = self.rename_historical_session(&request);
            let _ = self.event_tx.send(request.result(result));
            return;
        }
        let row = &request.session;
        if !self.owns_rename_target(row) || !agents::supports_session_rename(row.harness) {
            let _ = self.event_tx.send(request.result(Err(CHANGED.into())));
            return;
        }
        self.invalidate_auto_title_generation();
        if self.idle_retirement.retired {
            // Resume the bound live session, even while previewing another chat.
            self.start_process_from(self.active_session.clone(), None, true);
        }
        if self.process.is_none() {
            let _ = self
                .event_tx
                .send(request.result(Err("The session is not connected".into())));
            return;
        }
        self.idle_retirement.queued_renames.push_back(request);
        self.send_resumed_commands();
    }

    fn rename_historical_session(&self, request: &RenameRequest) -> Result<SessionSummary, String> {
        let row = &request.session;
        self.check_rename_target(row)?;
        let config = configuration_for_target(
            &self.process_command,
            self.state.as_ref(),
            LaunchTarget::Session(&row.path, Some(row.harness)),
        )?;
        if config.profile_id != row.profile_id {
            return Err(CHANGED.into());
        }
        agents::rename_session(
            &config,
            row.harness,
            &row.project,
            &row.path,
            &row.id,
            &request.name,
        )?;
        self.save_rename(request)
    }

    fn owns_rename_target(&self, row: &SessionSummary) -> bool {
        self.active_session.as_ref() == Some(&row.path)
            && self.harness == Some(row.harness)
            && self.process_command.profile_id == row.profile_id
    }

    fn live_rename_matches(&self, row: &SessionSummary) -> bool {
        self.owns_rename_target(row)
            && self
                .active_snapshot()
                .session
                .as_ref()
                .is_some_and(|session| {
                    session.session_id == row.id || row.id == row.path.to_string_lossy()
                })
    }

    pub(super) fn send_live_rename(&mut self, request: RenameRequest) {
        let result = self.check_rename_target(&request.session).and_then(|()| {
            if !self.live_rename_matches(&request.session) {
                return Err(CHANGED.into());
            }
            self.process
                .as_mut()
                .ok_or("The session is not connected")?
                .send(SessionCommand::Rename {
                    name: request.name.clone(),
                })
        });
        match result {
            Ok(id) => {
                self.idle_retirement.invalidate();
                self.idle_retirement.requests.insert(id.clone());
                self.idle_retirement.renames.insert(id, request);
            }
            Err(message) => {
                let _ = self.event_tx.send(request.result(Err(message)));
            }
        }
    }

    pub(super) fn apply_rename_response(&mut self, response: &agents::SessionResponse) -> bool {
        let Some(request) = response
            .id
            .as_ref()
            .and_then(|id| self.idle_retirement.renames.remove(id))
        else {
            return false;
        };
        let result = match &response.result {
            Err(error) => Err(error.message.clone()),
            Ok(_) if request.sequence <= self.idle_retirement.renamed_through => {
                // A later rename has already succeeded on this transport.
                Err("A newer rename has already succeeded".into())
            }
            Ok(_) if !self.live_rename_matches(&request.session) => Err(CHANGED.into()),
            Ok(_) => {
                self.idle_retirement.renamed_through = request.sequence;
                let snapshot = self.active_snapshot_mut();
                if let Some(session) = &mut snapshot.session {
                    session.session_name = Some(request.name.clone());
                }
                snapshot.status = "Session named".into();
                let _ = self
                    .event_tx
                    .send(RuntimeEvent::SessionRenameConfirmed(request));
                self.publish();
                return true;
            }
        };
        let _ = self.event_tx.send(request.result(result));
        true
    }

    pub(super) fn reject_renames(&mut self, message: &str) {
        for request in self.idle_retirement.queued_renames.drain(..).chain(
            self.idle_retirement
                .renames
                .drain()
                .map(|(_, request)| request),
        ) {
            let _ = self.event_tx.send(request.result(Err(message.to_owned())));
        }
    }

    pub(super) fn save_rename(&self, request: &RenameRequest) -> Result<SessionSummary, String> {
        self.state
            .as_ref()
            .ok_or("Session database is unavailable")?
            .with(|store| store.save_session_title(&request.session, &request.name))
    }
}
