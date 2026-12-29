//! Account metadata and observations. Credentials remain owned by the adapter.
use std::{
    sync::{Mutex, OnceLock, mpsc},
    thread::Thread,
};

use crate::Backend;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountIdentity {
    pub authority: String,
    pub principal_id: Option<String>,
    pub workspace_id: Option<String>,
    pub email: Option<String>,
    pub label: Option<String>,
    pub workspace: Option<String>,
    pub plan: Option<String>,
    pub plan_id: Option<String>,
    pub upgrade_url: Option<String>,
}

impl AccountIdentity {
    pub fn display_name(&self) -> &str {
        self.email
            .as_deref()
            .or(self.label.as_deref())
            .unwrap_or(&self.authority)
    }

    fn same_principal(&self, other: &Self) -> bool {
        self.principal_id.is_some()
            && self.authority == other.authority
            && self.principal_id == other.principal_id
            && self.workspace_id == other.workspace_id
    }

    pub fn same_store_identity(&self, other: &Self) -> bool {
        self.authority == other.authority
            && self.principal_id == other.principal_id
            && self.workspace_id == other.workspace_id
            && self.email == other.email
            && self.workspace == other.workspace
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountAuthState {
    #[default]
    Unknown,
    Configured,
    SignedIn,
    SignedOut,
    NeedsAuth,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountCapabilities {
    pub discover: bool,
    pub identity: bool,
    pub limits: bool,
    pub login: bool,
    pub logout: bool,
    pub external_changes: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountSource {
    pub backend: Backend,
    pub profile_id: Option<String>,
    /// Project where the adapter resolved this source; provenance, not identity.
    pub context: String,
    pub provider: String,
    pub credential_source: String,
    #[serde(default)]
    pub incarnation: Option<String>,
}

impl AccountSource {
    pub(crate) fn for_run(mut self) -> Self {
        self.incarnation = Some(uuid::Uuid::new_v4().to_string());
        self
    }

    pub fn key(&self) -> String {
        serde_json::to_string(&(
            self.backend,
            &self.profile_id,
            &self.credential_source,
            &self.provider,
            &self.incarnation,
        ))
        .expect("account source serializes")
    }

    pub fn same_store(&self, other: &Self) -> bool {
        self.backend == other.backend
            && self.profile_id == other.profile_id
            && self.credential_source == other.credential_source
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum AccountQuotaValue {
    Balance {
        remaining: f64,
        unit: String,
    },
    Usage {
        used: f64,
        limit: Option<f64>,
        unit: String,
    },
    Unlimited,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountLimit {
    pub key: String,
    pub label: String,
    pub pool_id: Option<String>,
    pub duration_seconds: Option<u64>,
    pub remaining_percent: Option<f64>,
    #[serde(default)]
    pub value: Option<AccountQuotaValue>,
    pub resets_at: Option<i64>,
    pub observed_at: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountObservation {
    pub source: AccountSource,
    pub identity: Option<AccountIdentity>,
    pub auth: AccountAuthState,
    pub limits: Vec<AccountLimit>,
    /// False means that omitted windows are unchanged, not removed.
    pub complete_limits: bool,
    pub limits_failed: bool,
    pub observed_at: i64,
    pub capabilities: AccountCapabilities,
}

pub struct AccountDiscovery {
    pub source: AccountSource,
    pub observations: Vec<AccountObservation>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Account {
    pub id: String,
    pub identity: AccountIdentity,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountConnection {
    pub available: bool,
    pub id: String,
    pub source: AccountSource,
    pub account_id: Option<String>,
    pub auth: AccountAuthState,
    pub capabilities: AccountCapabilities,
    pub limits: Vec<AccountLimit>,
    pub observed_at: i64,
    pub last_attempt_at: i64,
    pub refresh_failed: bool,
}

impl AccountConnection {
    fn merge_limits(&mut self, limits: Vec<AccountLimit>) {
        for limit in limits {
            if limit
                .remaining_percent
                .is_some_and(|p| !p.is_finite() || !(0.0..=100.0).contains(&p))
            {
                continue;
            }
            if let Some(old) = self.limits.iter_mut().find(|old| old.key == limit.key) {
                if limit.observed_at >= old.observed_at {
                    let mut limit = limit;
                    limit.duration_seconds = limit.duration_seconds.or(old.duration_seconds);
                    limit.resets_at = limit.resets_at.or(old.resets_at);
                    *old = limit;
                }
            } else {
                self.limits.push(limit);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AccountBindingEvidence {
    ObservedAtStartup,
    Confirmed,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RunAccountBinding {
    pub run_id: String,
    pub connection_id: String,
    pub account_id: Option<String>,
    pub observed_at: i64,
    pub ended_at: Option<i64>,
    pub evidence: AccountBindingEvidence,
    #[serde(default)]
    pub project: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AccountsSnapshot {
    pub accounts: Vec<Account>,
    pub connections: Vec<AccountConnection>,
    pub bindings: Vec<RunAccountBinding>,
}

impl AccountsSnapshot {
    pub fn normalize_connections(&mut self) {
        for binding in &mut self.bindings {
            if binding.project.is_empty()
                && let Some(connection) = self
                    .connections
                    .iter()
                    .find(|c| c.id == binding.connection_id)
            {
                binding.project = connection.source.context.clone();
            }
        }
        let mut connections: Vec<AccountConnection> = Vec::new();
        for mut connection in std::mem::take(&mut self.connections) {
            // Older environment sources recorded only a variable name. Their
            // origin cannot be recovered. Hide them but retain run history.
            if connection
                .source
                .credential_source
                .strip_prefix("environment:")
                .is_some_and(|origin| !origin.starts_with('['))
            {
                connection.available = false;
            }
            if let Some(current) = connections
                .iter_mut()
                .find(|c| c.source.key() == connection.source.key())
            {
                for binding in &mut self.bindings {
                    if binding.connection_id == connection.id {
                        binding.connection_id = current.id.clone();
                    }
                }
                if (connection.observed_at, connection.last_attempt_at)
                    >= (current.observed_at, current.last_attempt_at)
                {
                    connection.id = current.id.clone();
                    *current = connection;
                }
            } else {
                connections.push(connection);
            }
        }
        let active_antigravity_cli_profiles: std::collections::HashSet<Option<String>> =
            connections
                .iter()
                .filter(|c| c.available && is_antigravity_store(&c.source, "antigravity-cli"))
                .map(|c| c.source.profile_id.clone())
                .collect();
        for connection in &mut connections {
            if is_antigravity_store(&connection.source, "antigravity-acp")
                && active_antigravity_cli_profiles.contains(&connection.source.profile_id)
            {
                connection.available = false;
            }
        }
        self.connections = connections;
    }

    pub fn account(&self, id: &str) -> Option<&Account> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn apply(&mut self, observation: AccountObservation) {
        let key = observation.source.key();
        let previous = self.connections.iter().find(|c| c.source.key() == key);
        if previous.is_some_and(|c| c.observed_at > observation.observed_at) {
            return;
        }
        let account_id = observation.identity.as_ref().map(|identity| {
            // Display-only identities stay local to a connection. Never merge by email.
            let existing = self
                .accounts
                .iter()
                .find(|a| a.identity.same_principal(identity))
                .or_else(|| {
                    previous
                        .and_then(|c| c.account_id.as_deref())
                        .and_then(|id| self.account(id))
                        .filter(|a| a.identity.same_store_identity(identity))
                });
            existing
                .map(|a| a.id.clone())
                .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
        });
        let inherited_limits = if previous.is_none()
            && !observation.complete_limits
            && matches!(
                observation.auth,
                AccountAuthState::SignedIn | AccountAuthState::Configured
            ) {
            self.connections
                .iter()
                .filter(|connection| {
                    connection.source.same_store(&observation.source)
                        && connection.source.provider == observation.source.provider
                        && connection
                            .account_id
                            .as_deref()
                            .and_then(|id| self.account(id))
                            .zip(observation.identity.as_ref())
                            .is_some_and(|(known, current)| {
                                known.identity.same_store_identity(current)
                            })
                })
                .flat_map(|c| c.limits.clone())
                .collect()
        } else {
            Vec::new()
        };
        if let Some(identity) = observation.identity {
            let id = account_id.clone().expect("identity has account id");
            if let Some(account) = self.accounts.iter_mut().find(|a| a.id == id) {
                account.identity = identity;
            } else {
                self.accounts.push(Account { id, identity });
            }
        }
        let connection = match self.connections.iter_mut().find(|c| c.source.key() == key) {
            Some(connection) => connection,
            None => {
                self.connections.push(AccountConnection {
                    available: true,
                    id: uuid::Uuid::new_v4().to_string(),
                    source: observation.source.clone(),
                    account_id: None,
                    auth: AccountAuthState::Unknown,
                    capabilities: observation.capabilities,
                    limits: Vec::new(),
                    observed_at: 0,
                    last_attempt_at: 0,
                    refresh_failed: false,
                });
                self.connections.last_mut().expect("inserted connection")
            }
        };
        let changed_account = connection.account_id != account_id;
        if changed_account || observation.auth == AccountAuthState::SignedOut {
            connection.limits.clear();
        } else if observation.complete_limits {
            connection
                .limits
                .retain(|old| observation.limits.iter().any(|new| new.key == old.key));
        }
        connection.merge_limits(inherited_limits);
        connection.merge_limits(observation.limits);
        connection.available = true;
        connection.account_id = account_id;
        connection.source = observation.source;
        connection.auth = observation.auth;
        connection.capabilities = observation.capabilities;
        connection.observed_at = observation.observed_at;
        connection.last_attempt_at = observation.observed_at;
        connection.refresh_failed = observation.limits_failed;
        if is_antigravity_store(&connection.source, "antigravity-cli") {
            let profile_id = connection.source.profile_id.clone();
            for existing in &mut self.connections {
                if is_antigravity_store(&existing.source, "antigravity-acp")
                    && existing.source.profile_id == profile_id
                {
                    existing.available = false;
                }
            }
        }
    }

    pub fn observe_limits(&mut self, source: &AccountSource, limits: Vec<AccountLimit>) {
        if limits.is_empty() {
            return;
        }
        let Some(origin) = self.connections.iter().find(|c| {
            c.source.key() == source.key()
                && c.available
                && matches!(
                    c.auth,
                    AccountAuthState::SignedIn | AccountAuthState::Configured
                )
        }) else {
            return;
        };
        let identity = origin
            .account_id
            .as_deref()
            .and_then(|id| self.account(id))
            .map(|a| a.identity.clone());
        let accounts = &self.accounts;
        for connection in &mut self.connections {
            let same_identity = identity.as_ref().is_some_and(|identity| {
                accounts.iter().any(|account| {
                    Some(&account.id) == connection.account_id.as_ref()
                        && account.identity.same_store_identity(identity)
                })
            });
            if connection.available
                && matches!(
                    connection.auth,
                    AccountAuthState::SignedIn | AccountAuthState::Configured
                )
                && connection.source.same_store(source)
                && connection.source.provider == source.provider
                && (connection.source.key() == source.key() || same_identity)
            {
                connection.merge_limits(limits.clone());
                connection.refresh_failed = false;
            }
        }
    }

    pub fn bind(
        &mut self,
        run_id: String,
        source: &AccountSource,
        at: i64,
        evidence: AccountBindingEvidence,
    ) {
        let Some(connection) = self
            .connections
            .iter()
            .find(|c| c.source.key() == source.key())
        else {
            return;
        };
        let connection_id = connection.id.clone();
        let account_id = connection.account_id.clone();
        if let Some(previous) = self
            .bindings
            .iter_mut()
            .rev()
            .find(|b| b.run_id == run_id && b.ended_at.is_none())
        {
            if previous.account_id == account_id && previous.connection_id == connection_id {
                return;
            }
            previous.ended_at = Some(at);
        }
        self.bindings.push(RunAccountBinding {
            run_id,
            connection_id,
            account_id,
            observed_at: at,
            ended_at: None,
            evidence,
            project: source.context.clone(),
        });
    }
}

#[derive(Clone, Debug)]
pub enum AccountEvent {
    Observed {
        observation: Box<AccountObservation>,
        run_id: Option<String>,
        evidence: AccountBindingEvidence,
    },
    AuthInvalidated {
        source: AccountSource,
    },
    LimitsObserved {
        source: AccountSource,
        limits: Vec<AccountLimit>,
    },
    LimitsStale {
        backend: Backend,
        profile_id: Option<String>,
    },
    LoginChanged {
        backend: Backend,
        profile_id: Option<String>,
    },
    Disconnected {
        source: AccountSource,
    },
}

type Subscriber = (mpsc::Sender<AccountEvent>, Thread);
fn subscribers() -> &'static Mutex<Vec<Subscriber>> {
    static SUBSCRIBERS: OnceLock<Mutex<Vec<Subscriber>>> = OnceLock::new();
    SUBSCRIBERS.get_or_init(Mutex::default)
}

pub fn subscribe_accounts(wake: Thread) -> mpsc::Receiver<AccountEvent> {
    let (tx, rx) = mpsc::channel();
    subscribers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push((tx, wake));
    rx
}

pub(crate) fn publish_account_observation(observation: AccountObservation, run_id: Option<String>) {
    publish_account_event(AccountEvent::Observed {
        observation: Box::new(observation),
        run_id,
        evidence: AccountBindingEvidence::ObservedAtStartup,
    });
}

pub(crate) fn publish_account_event(event: AccountEvent) {
    subscribers()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|(tx, wake)| {
            let keep = tx.send(event.clone()).is_ok();
            if keep {
                wake.unpark();
            }
            keep
        });
}

pub fn account_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn is_antigravity_store(source: &AccountSource, dir_name: &str) -> bool {
    source.backend == Backend::Antigravity
        && source
            .credential_source
            .strip_prefix("native:")
            .is_some_and(|path| {
                std::path::Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    == Some(dir_name)
            })
}

#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
