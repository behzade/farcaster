use super::*;
use agents::accounts::{
    AccountAuthState, AccountEvent, AccountsSnapshot, account_now, subscribe_accounts,
};
use std::collections::HashMap;
use std::path::Path;

const MANUAL_REFRESH_STALE_SECS: i64 = 60;
const AUTO_REFRESH_STALE_SECS: i64 = 300;
const TURN_REFRESH_STALE_SECS: i64 = 60;

type ReadResult = (u64, Result<agents::accounts::AccountDiscovery, String>);

pub(super) struct AccountService {
    snapshot: AccountsSnapshot,
    state: Option<farcaster_storage::SharedStateStore>,
    events: mpsc::Receiver<AccountEvent>,
    reads: mpsc::Receiver<(String, ReadResult)>,
    sender: mpsc::Sender<(String, ReadResult)>,
    generation: u64,
    pending: HashSet<String>,
    awaiting_identity: HashSet<String>,
    last_checked: HashMap<String, i64>,
    refresh_max_age: Option<i64>,
    stale_scopes: HashMap<(Backend, Option<String>), i64>,
    dirty: bool,
    enabled: bool,
    project: Option<std::path::PathBuf>,
    profiles: Vec<agents::HarnessProfile>,
    proxy: Option<String>,
}

impl AccountService {
    pub(super) fn new(
        mut state: Option<farcaster_storage::SharedStateStore>,
        enabled: bool,
    ) -> Self {
        let loaded = state
            .as_ref()
            .map(|s| s.with(|s| s.load_accounts()))
            .transpose();
        let mut snapshot = match loaded {
            Ok(snapshot) => snapshot.unwrap_or_default(),
            Err(error) => {
                zlog::warn!("Account metadata could not be loaded; persistence disabled: {error}");
                state = None;
                AccountsSnapshot::default()
            }
        };
        snapshot.normalize_connections();
        for binding in &mut snapshot.bindings {
            if binding.ended_at.is_none() {
                binding.ended_at = Some(account_now());
            }
        }
        let (sender, reads) = mpsc::channel();
        Self {
            snapshot,
            state,
            events: subscribe_accounts(thread::current()),
            reads,
            sender,
            generation: 0,
            pending: HashSet::new(),
            awaiting_identity: HashSet::new(),
            last_checked: HashMap::new(),
            refresh_max_age: None,
            stale_scopes: HashMap::new(),
            dirty: true,
            enabled,
            project: None,
            profiles: Vec::new(),
            proxy: None,
        }
    }

    pub(super) fn refresh(&mut self) {
        self.invalidate();
        self.request_refresh(MANUAL_REFRESH_STALE_SECS);
    }

    pub(super) fn refresh_stale(&mut self) {
        self.request_refresh(AUTO_REFRESH_STALE_SECS);
    }

    fn request_refresh(&mut self, max_age_secs: i64) {
        self.refresh_max_age = Some(
            self.refresh_max_age
                .map_or(max_age_secs, |current| current.min(max_age_secs)),
        );
    }

    pub(super) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if !self.pending.is_empty() {
            self.request_refresh(MANUAL_REFRESH_STALE_SECS);
        }
    }

    fn await_identity(&mut self, matches: impl Fn(&agents::accounts::AccountConnection) -> bool) {
        let mut ids = HashSet::new();
        for connection in &self.snapshot.connections {
            if matches(connection) {
                self.awaiting_identity.insert(connection.id.clone());
                self.last_checked.remove(&source_scope(&connection.source));
                ids.insert(connection.id.clone());
            }
        }
        for binding in &mut self.snapshot.bindings {
            if binding.ended_at.is_none() && ids.contains(&binding.connection_id) {
                binding.ended_at = Some(account_now());
            }
        }
    }

    fn observe(&mut self, observation: agents::accounts::AccountObservation) {
        let key = observation.source.key();
        let at = observation.observed_at;
        self.snapshot.apply(observation);
        if let Some(connection) = self.snapshot.connections.iter().find(|c| {
            c.source.key() == key && c.observed_at == at && c.auth != AccountAuthState::Unknown
        }) {
            self.awaiting_identity.remove(&connection.id);
        }
    }

    fn is_scope_stale(
        &self,
        backend: Backend,
        profile_id: Option<&str>,
        max_age_secs: i64,
        now: i64,
    ) -> bool {
        let scope = scope_key(backend, profile_id);
        let connections: Vec<_> = self
            .snapshot
            .connections
            .iter()
            .filter(|c| {
                c.available
                    && c.source.backend == backend
                    && c.source.profile_id.as_deref() == profile_id
            })
            .collect();
        if connections.is_empty() {
            return self
                .last_checked
                .get(&scope)
                .is_none_or(|checked| now.saturating_sub(*checked) >= max_age_secs);
        }
        if connections.iter().any(|c| {
            self.awaiting_identity.contains(&c.id)
                || matches!(
                    c.auth,
                    AccountAuthState::Unknown | AccountAuthState::NeedsAuth
                )
        }) {
            return true;
        }
        if connections.iter().any(|c| c.refresh_failed) {
            if max_age_secs <= MANUAL_REFRESH_STALE_SECS {
                return true;
            }
            let last_attempt = connections
                .iter()
                .map(|c| c.last_attempt_at)
                .max()
                .unwrap_or(0);
            if now.saturating_sub(last_attempt) >= MANUAL_REFRESH_STALE_SECS {
                return true;
            }
        }
        let expects_limits = agents::account_capabilities(backend).limits;
        let base_connections: Vec<_> = connections
            .iter()
            .copied()
            .filter(|c| c.source.incarnation.is_none())
            .collect();
        let active = if base_connections.is_empty() {
            &connections
        } else {
            &base_connections
        };
        if expects_limits
            && active
                .iter()
                .any(|c| c.auth == AccountAuthState::SignedIn && c.limits.is_empty())
        {
            return self
                .last_checked
                .get(&scope)
                .is_none_or(|checked| now.saturating_sub(*checked) >= max_age_secs);
        }
        let freshest = connections
            .iter()
            .map(|c| {
                if expects_limits && c.auth == AccountAuthState::SignedIn {
                    c.limits
                        .iter()
                        .map(|limit| limit.observed_at)
                        .max()
                        .unwrap_or(c.observed_at)
                } else {
                    c.observed_at.max(c.last_attempt_at)
                }
            })
            .max()
            .unwrap_or(0);
        now.saturating_sub(freshest) >= max_age_secs
    }

    pub(super) fn tick(
        &mut self,
        command: &AgentLaunchConfig,
        project: &Path,
        tx: &supervisor::UiEventSender,
    ) {
        if self.project.as_deref() != Some(project) {
            self.project = Some(project.to_owned());
            self.invalidate();
        }
        if let Ok(profiles) = command.profiles.list()
            && (profiles != self.profiles || command.app_proxy != self.proxy)
        {
            self.profiles = profiles;
            self.proxy = command.app_proxy.clone();
            self.invalidate();
            for connection in &mut self.snapshot.connections {
                if let Some(profile) = &connection.source.profile_id
                    && !self.profiles.iter().any(|p| &p.id == profile)
                {
                    connection.available = false;
                }
            }
            self.dirty = true;
        }
        while let Ok(event) = self.events.try_recv() {
            match event {
                AccountEvent::Observed {
                    observation,
                    run_id,
                    evidence,
                } => {
                    let source = observation.source.clone();
                    let at = observation.observed_at;
                    self.observe(*observation);
                    if let Some(run_id) = run_id {
                        self.snapshot.bind(run_id, &source, at, evidence);
                    }
                    self.dirty = true;
                }
                AccountEvent::AuthInvalidated { source } => {
                    self.await_identity(|connection| {
                        connection.source.backend == source.backend
                            && connection.source.credential_source == source.credential_source
                    });
                    self.invalidate();
                    self.dirty = true;
                }
                AccountEvent::Disconnected { source } => {
                    if let Some(connection) = self
                        .snapshot
                        .connections
                        .iter()
                        .find(|c| c.source == source)
                    {
                        for binding in &mut self.snapshot.bindings {
                            if binding.connection_id == connection.id && binding.ended_at.is_none()
                            {
                                binding.ended_at = Some(account_now());
                            }
                        }
                    }
                    self.dirty = true;
                }
                AccountEvent::LimitsObserved { source, limits } => {
                    if self.snapshot.connections.iter().any(|c| {
                        c.source.key() == source.key() && self.awaiting_identity.contains(&c.id)
                    }) {
                        continue;
                    }
                    self.snapshot.observe_limits(&source, limits);
                    self.dirty = true;
                }
                AccountEvent::LimitsStale {
                    backend,
                    profile_id,
                } => {
                    let entry = self
                        .stale_scopes
                        .entry((backend, profile_id))
                        .or_insert(TURN_REFRESH_STALE_SECS);
                    *entry = (*entry).min(TURN_REFRESH_STALE_SECS);
                }
                AccountEvent::LoginChanged {
                    backend,
                    profile_id,
                } => {
                    self.last_checked
                        .remove(&scope_key(backend, profile_id.as_deref()));
                    let stores: HashSet<_> = self
                        .snapshot
                        .connections
                        .iter()
                        .filter(|c| {
                            c.source.backend == backend && c.source.profile_id == profile_id
                        })
                        .map(|c| c.source.credential_source.clone())
                        .collect();
                    self.await_identity(|c| {
                        c.source.backend == backend
                            && (c.source.profile_id == profile_id
                                || stores.contains(&c.source.credential_source))
                    });
                    self.invalidate();
                    self.dirty = true;
                }
            }
        }
        while let Ok((scope, (generation, result))) = self.reads.try_recv() {
            self.pending.remove(&scope);
            if generation != self.generation {
                self.request_refresh(MANUAL_REFRESH_STALE_SECS);
                continue;
            }
            let now = account_now();
            self.last_checked.insert(scope.clone(), now);
            match result {
                Ok(discovery) => {
                    let keys: HashSet<_> = discovery
                        .observations
                        .iter()
                        .map(|o| o.source.key())
                        .collect();
                    for connection in &mut self.snapshot.connections {
                        if connection.source.incarnation.is_none()
                            && connection.source.same_store(&discovery.source)
                            && !keys.contains(&connection.source.key())
                        {
                            connection.auth = AccountAuthState::SignedOut;
                            connection.account_id = None;
                            connection.limits.clear();
                            connection.observed_at = now;
                            connection.last_attempt_at = now;
                            connection.refresh_failed = false;
                        }
                    }
                    for observation in discovery.observations {
                        self.observe(observation);
                    }
                }
                Err(_) => {
                    for connection in &mut self.snapshot.connections {
                        if source_scope(&connection.source) == scope {
                            connection.last_attempt_at = now;
                            connection.refresh_failed = true;
                        }
                    }
                }
            }
            self.dirty = true;
        }
        if self.enabled && (self.refresh_max_age.is_some() || !self.stale_scopes.is_empty()) {
            let now = account_now();
            let mut targets: Vec<(Backend, Option<String>, i64)> = Vec::new();
            if let Some(max_age) = self.refresh_max_age.take() {
                let profiles = self.profiles.clone();
                targets.extend(
                    Backend::ALL
                        .iter()
                        .copied()
                        .map(|b| (b, None, max_age))
                        .chain(
                            profiles
                                .into_iter()
                                .map(|p| (p.backend, Some(p.id), max_age)),
                        ),
                );
            }
            for ((backend, profile_id), max_age) in self.stale_scopes.drain() {
                if let Some(existing) = targets
                    .iter_mut()
                    .find(|(b, p, _)| *b == backend && *p == profile_id)
                {
                    existing.2 = existing.2.min(max_age);
                } else {
                    targets.push((backend, profile_id, max_age));
                }
            }
            for (backend, profile_id, max_age) in targets {
                if !agents::account_capabilities(backend).discover {
                    continue;
                }
                if !self.is_scope_stale(backend, profile_id.as_deref(), max_age, now) {
                    continue;
                }
                let scope = scope_key(backend, profile_id.as_deref());
                if self.pending.contains(&scope) {
                    continue;
                }
                let mut config = command.clone();
                config.profile_id = profile_id;
                let project = project.to_owned();
                let generation = self.generation;
                let tx = self.sender.clone();
                let wake = thread::current();
                self.pending.insert(scope.clone());
                thread::spawn(move || {
                    let result = agents::read_accounts(&config, backend, &project);
                    let _ = tx.send((scope, (generation, result)));
                    wake.unpark();
                });
            }
        }
        if self.dirty {
            if let Some(state) = &self.state
                && let Err(error) = state.with(|s| s.save_accounts(&self.snapshot))
            {
                zlog::warn!("Account metadata could not be saved: {error}");
            }
            let _ = tx.send(RuntimeEvent::AccountsChanged(Arc::new(
                self.snapshot.clone(),
            )));
            self.dirty = false;
        }
    }
}

fn scope_key(backend: Backend, profile_id: Option<&str>) -> String {
    serde_json::to_string(&(backend, profile_id)).expect("account scope serializes")
}

fn source_scope(source: &agents::accounts::AccountSource) -> String {
    scope_key(source.backend, source.profile_id.as_deref())
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
