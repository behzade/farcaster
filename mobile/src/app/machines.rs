use super::{
    ConfirmedPeer, PairingStatus, SessionScreen, drafts,
    remote::{Remote, SavedPrompt},
};
use farcaster_pairing::sessions::{
    Client, RemoteRequest as Request, RemoteResponse as Response, RemoteSession as Session,
};
use gpui::{App, Context, Task, Window};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct SavedMachine {
    pub(super) peer: ConfirmedPeer,
    selected: Option<super::checkpoint::SavedSession>,
    #[serde(default)]
    desktop_draft: bool,
    pending: Vec<SavedPrompt>,
}

pub(super) struct Machine {
    pub(super) saved: SavedMachine,
    sessions: Arc<Vec<Session>>,
    drafts: Option<drafts::Drafts>,
    online: Option<bool>,
    more: bool,
    lookup: Option<Task<()>>,
}

pub(crate) struct MachineGroup {
    pub(crate) key: String,
    pub(crate) name: String,
    pub(crate) status: &'static str,
    pub(crate) active: bool,
    pub(crate) more: bool,
    pub(crate) sessions: Arc<Vec<Session>>,
}

impl Machine {
    pub(super) fn new(peer: ConfirmedPeer) -> Self {
        Self::from_saved(SavedMachine {
            peer,
            selected: None,
            desktop_draft: false,
            pending: Vec::new(),
        })
    }
    fn from_saved(saved: SavedMachine) -> Self {
        Self {
            saved,
            sessions: Default::default(),
            drafts: None,
            online: None,
            more: false,
            lookup: None,
        }
    }
}

pub(super) fn restore(saved: Vec<SavedMachine>, active: Option<&ConfirmedPeer>) -> Vec<Machine> {
    let mut ids = std::collections::HashSet::new();
    if let Some(p) = active {
        ids.insert(p.peer_id.clone());
    }
    saved
        .into_iter()
        .filter(|m| m.peer.clone().validate().is_some() && ids.insert(m.peer.peer_id.clone()))
        .filter_map(|mut saved| {
            let owner = saved.peer.device_id()?;
            saved.selected = saved
                .selected
                .and_then(|s| s.resolve(owner))
                .map(super::checkpoint::SavedSession::Qualified);
            saved.pending.retain_mut(|p| p.qualify(owner));
            Some(Machine::from_saved(saved))
        })
        .collect()
}

impl SessionScreen {
    pub(super) fn sync_desktop_peers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(host) = &self.host else { return };
        let peers = (host.peers)();
        let approved = |id: &str| peers.iter().any(|(peer, _)| peer.id().to_string() == id);
        self.machines.retain(|m| approved(&m.saved.peer.peer_id));
        let active = self.pairing.confirmed_peer().map(|p| p.peer_id.clone());
        for (peer, name) in &peers {
            let mut saved = ConfirmedPeer::from_peer(peer);
            if active.as_ref() == Some(&saved.peer_id)
                || self
                    .machines
                    .iter()
                    .any(|m| m.saved.peer.peer_id == saved.peer_id)
            {
                continue;
            }
            saved.name = name.clone();
            self.machines.push(Machine::new(saved));
        }
        if active.is_some_and(|id| !approved(&id)) {
            self.capture_draft(cx);
            self.clear_remote();
            self.pairing = PairingStatus::Unpaired;
            self.drafts = drafts::open(None, None, None, &mut None);
            self.clear_composer(window, cx);
            self.save();
        }
        if matches!(self.pairing, PairingStatus::Unpaired)
            && let Some(key) = self.machines.first().map(|m| m.saved.peer.peer_id.clone())
        {
            self.switch_machine(&key, window, cx);
        }
        self.refresh_machines(false, cx);
        cx.notify();
    }

    pub(super) fn machine_busy(&self) -> bool {
        self.remote.sending() || self.dictation_status.is_some() || self.voice.delivering()
    }
    pub(super) fn park_machine(&mut self, cx: &App) {
        if let Some(peer) = self.pairing.confirmed_peer().cloned() {
            self.capture_draft(cx);
            let selected = self
                .remote
                .selected
                .as_ref()
                .map(|s| s.id)
                .or(self.remote.restore_id);
            self.machines.push(Machine {
                saved: SavedMachine {
                    peer,
                    selected: selected.map(super::checkpoint::SavedSession::Qualified),
                    desktop_draft: self.remote.desktop_draft(),
                    pending: self.remote.saved_prompts(),
                },
                sessions: self.remote.sessions.clone(),
                drafts: Some(std::mem::replace(
                    &mut self.drafts,
                    drafts::open(None, None, None, &mut None),
                )),
                online: Some(self.remote.connected()),
                more: self.remote.more,
                lookup: None,
            });
        }
        self.clear_remote();
    }
    pub(crate) fn switch_machine(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.activate_machine(key, window, cx) {
            return false;
        }
        self.connect_paired(cx);
        true
    }

    pub(super) fn activate_machine(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self
            .pairing
            .confirmed_peer()
            .is_some_and(|p| p.peer_id == key)
        {
            return true;
        }
        if self.machine_busy() {
            return false;
        }
        let Some(i) = self
            .machines
            .iter()
            .position(|m| m.saved.peer.peer_id == key)
        else {
            return false;
        };
        self.pairing_task = None;
        let next = self.machines.remove(i);
        self.park_machine(cx);
        let owner = next.saved.peer.device_id();
        let selected = owner.and_then(|id| next.saved.selected?.resolve(id));
        self.remote = Remote::new(
            owner,
            selected,
            next.saved.desktop_draft,
            next.saved.pending,
        );
        self.remote.sessions = next.sessions;
        self.remote.more = next.more;
        self.drafts = next.drafts.unwrap_or_else(|| {
            drafts::open(
                self.checkpoint_path.as_deref(),
                Some(&next.saved.peer),
                selected,
                &mut self.legacy_draft,
            )
        });
        let draft = self.drafts.current();
        let selection = draft.restore_range();
        self.composer.update(cx, |input, cx| {
            input.set_value(draft.text, window, cx);
            input.set_selected_range(selection, cx);
        });
        self.draft_attachment = self
            .drafts
            .current_upload()
            .and_then(super::DraftAttachment::load);
        self.machine_name.update(cx, |input, cx| {
            input.set_value(next.saved.peer.label(), window, cx)
        });
        self.pairing = PairingStatus::Paired(next.saved.peer);
        self.save();
        cx.notify();
        true
    }

    pub(super) fn paired_machine(&self, id: farcaster_pairing::DeviceId) -> Option<&ConfirmedPeer> {
        self.pairing
            .confirmed_peer()
            .into_iter()
            .chain(self.machines.iter().map(|machine| &machine.saved.peer))
            .find(|peer| peer.device_id() == Some(id))
    }
    pub(crate) fn rename_device(&mut self, cx: &mut Context<Self>) {
        let name = self
            .device_name_input
            .read(cx)
            .value()
            .trim()
            .chars()
            .filter(|c| !c.is_control())
            .take(80)
            .collect::<String>();
        if name.is_empty() {
            return;
        }
        if let Some(host) = &self.host
            && let Err(e) = (host.rename)(&name)
        {
            self.pairing_error = Some(e.to_string());
            cx.notify();
            return;
        }
        self.device_name = name;
        self.save();
        self.identify(cx);
        cx.notify();
    }

    pub(super) fn identify(&self, cx: &mut Context<Self>) {
        if let Some(client) = self.remote.client.clone() {
            let name = self
                .host
                .as_ref()
                .map_or_else(|| self.device_name.clone(), |h| (h.name)());
            cx.spawn(async move |_, _| {
                let _ = super::remote::request(client, Request::Identify { name }).await;
            })
            .detach();
        }
    }
    pub(crate) fn rename_machine(&mut self, cx: &mut Context<Self>) {
        if let PairingStatus::Paired(peer) = &mut self.pairing {
            peer.alias = self
                .machine_name
                .read(cx)
                .value()
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            self.save();
            cx.notify();
        }
    }
    pub(super) fn machine_groups(&self) -> Vec<MachineGroup> {
        let mut groups = self
            .machines
            .iter()
            .map(|m| MachineGroup {
                key: m.saved.peer.peer_id.clone(),
                name: m.saved.peer.label(),
                active: false,
                status: match m.online {
                    Some(true) => "Online",
                    Some(false) => "Offline",
                    None => "Checking…",
                },
                sessions: m.sessions.clone(),
                more: m.more,
            })
            .collect::<Vec<_>>();
        if let Some(peer) = self.pairing.confirmed_peer() {
            groups.push(MachineGroup {
                key: peer.peer_id.clone(),
                name: peer.label(),
                status: if self.remote.connected() {
                    "Online"
                } else if self.remote.connecting {
                    "Connecting…"
                } else {
                    "Offline"
                },
                active: true,
                more: self.remote.more,
                sessions: self.remote.sessions.clone(),
            });
        }
        groups.sort_by(|a, b| (&a.name, &a.key).cmp(&(&b.name, &b.key)));
        groups
    }

    pub(crate) fn load_more_sessions(&mut self, grouped: bool, cx: &mut Context<Self>) {
        if self.remote.more {
            self.refresh_catalog(true, cx);
        }
        if !grouped {
            self.refresh_machines(true, cx);
        }
    }

    pub(super) fn refresh_machines(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(path) = self.pairing_key_path() else {
            return;
        };
        let query = self.sidebar_search.read(cx).value().to_string();
        for machine in &mut self.machines {
            if append && !machine.more {
                continue;
            }
            let offset = if append {
                machine.sessions.len()
            } else {
                machine.more = false;
                0
            };
            let Some(peer) = machine.saved.peer.route() else {
                continue;
            };
            let id = machine.saved.peer.peer_id.clone();
            let path = path.clone();
            let query = query.clone();
            machine.lookup = Some(cx.spawn(async move |weak, cx| {
                if !append {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(180))
                        .await;
                }
                let result = farcaster_pairing::run(async move {
                    let key = farcaster_pairing::load_or_create_identity(&path)?;
                    let client = Client::connect(key, &peer).await?;
                    let response = client.request(Request::Catalog { query, offset }).await?;
                    Ok((client.address(), response))
                })
                .await;
                let _ = weak.update(cx, |this, cx| {
                    let Some(machine) = this
                        .machines
                        .iter_mut()
                        .find(|m| m.saved.peer.peer_id == id)
                    else {
                        return;
                    };
                    if let Ok((
                        addr,
                        Response::Catalog {
                            sessions,
                            more,
                            machine_name,
                        },
                    )) = result
                    {
                        machine.saved.peer.host = addr.to_string();
                        machine.saved.peer.name = machine_name;
                        if append {
                            Arc::make_mut(&mut machine.sessions).extend(sessions);
                        } else {
                            machine.sessions = Arc::new(sessions);
                        }
                        machine.more = more;
                        machine.online = Some(true);
                        this.save();
                    } else {
                        machine.online = Some(false);
                    }
                    cx.notify();
                });
            }));
        }
    }
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;
