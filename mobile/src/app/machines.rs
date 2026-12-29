use super::{
    ConfirmedPeer, PairingStatus, SessionScreen, drafts,
    remote::{Remote, SavedPrompt},
};
use farcaster_pairing::sessions::{
    RemoteRequest as Request, RemoteResponse as Response, RemoteSession as Session, SidebarCounts,
};
use gpui::{App, Context, Task, Window};
use minicbor::{Decode, Encode};
use std::sync::Arc;

#[derive(Clone, Encode, Decode)]
pub(super) struct SavedMachine {
    #[n(0)]
    pub(super) peer: ConfirmedPeer,
    #[cbor(n(1), with = "farcaster_pairing::storage::session_id::optional")]
    selected: Option<farcaster_pairing::sessions::MachineSessionId>,
    #[n(2)]
    pending: Vec<SavedPrompt>,
}

pub(super) struct Machine {
    pub(super) saved: SavedMachine,
    sessions: SessionList,
    drafts: Option<drafts::Drafts>,
    online: Option<bool>,
    lookup: Option<Task<()>>,
}

#[derive(Clone, Default)]
pub(super) struct SessionList {
    pub(super) rows: Arc<Vec<Session>>,
    next_offset: Option<u32>,
}

impl SessionList {
    pub(super) fn request(&mut self, query: &str, append: bool) -> Option<(u32, Request)> {
        let offset = if append {
            self.next_offset?
        } else {
            self.next_offset = None;
            0
        };
        let request = Request::catalog(query.to_owned(), offset as usize);
        Some((offset, request))
    }

    pub(super) fn update(&mut self, offset: u32, sessions: Vec<Session>, counts: SidebarCounts) {
        self.next_offset = counts.next_offset(offset);
        if offset == 0 {
            self.rows = Arc::new(sessions);
        } else {
            Arc::make_mut(&mut self.rows).extend(sessions);
        }
    }
}

pub(crate) struct MachineGroup {
    pub(crate) key: farcaster_pairing::DeviceId,
    pub(crate) name: String,
    pub(crate) status: &'static str,
    pub(crate) active: bool,
    pub(crate) more: bool,
    pub(crate) sessions: Arc<Vec<Session>>,
}

impl SavedMachine {
    pub(super) fn new(peer: ConfirmedPeer) -> Self {
        Self {
            peer,
            selected: None,
            pending: Vec::new(),
        }
    }
}

impl Machine {
    pub(super) fn new(peer: ConfirmedPeer) -> Self {
        Self::from_saved(SavedMachine::new(peer))
    }
    fn from_saved(saved: SavedMachine) -> Self {
        Self {
            saved,
            sessions: Default::default(),
            drafts: None,
            online: None,
            lookup: None,
        }
    }
}

pub(super) fn restore(saved: Vec<SavedMachine>, active: Option<&ConfirmedPeer>) -> Vec<Machine> {
    let mut ids = std::collections::HashSet::new();
    if let Some(p) = active {
        ids.insert(p.peer_id);
    }
    saved
        .into_iter()
        .filter_map(|mut saved| {
            saved.peer = saved.peer.validate()?;
            if !ids.insert(saved.peer.peer_id) {
                return None;
            }
            let owner = saved.peer.peer_id;
            saved.selected = saved.selected.filter(|key| key.machine == owner);
            saved.pending.retain(|p| p.session.machine == owner);
            Some(Machine::from_saved(saved))
        })
        .collect()
}

impl SessionScreen {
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
                    selected,
                    pending: self.remote.saved_prompts(),
                },
                sessions: self.remote.sessions.clone(),
                drafts: Some(std::mem::replace(
                    &mut self.drafts,
                    drafts::open(None, None, None),
                )),
                online: Some(self.remote.connected()),
                lookup: None,
            });
        }
        self.clear_remote();
    }
    pub(crate) fn switch_machine(
        &mut self,
        key: farcaster_pairing::DeviceId,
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
        key: farcaster_pairing::DeviceId,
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
        let owner = Some(next.saved.peer.peer_id);
        let selected = next.saved.selected;
        self.remote = Remote::new(owner, selected, next.saved.pending);
        self.remote.sessions = next.sessions;
        self.drafts = next.drafts.unwrap_or_else(|| {
            drafts::open(
                self.checkpoint_path
                    .as_deref()
                    .and_then(std::path::Path::parent),
                owner,
                selected,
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
        if let Some(address) = next.saved.peer.addresses.first() {
            self.machine_address.update(cx, |input, cx| {
                input.set_value(address.to_string(), window, cx)
            });
        }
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
            .find(|peer| peer.peer_id == id)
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
        self.device_name = name;
        self.save();
        self.identify(cx);
        cx.notify();
    }

    pub(super) fn identify(&self, cx: &mut Context<Self>) {
        if let Some(client) = self.remote.client.clone() {
            let name = self.device_name.clone();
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
                key: m.saved.peer.peer_id,
                name: m.saved.peer.label(),
                active: false,
                status: match m.online {
                    Some(true) => "Online",
                    Some(false) => "Offline",
                    None => "Checking…",
                },
                sessions: m.sessions.rows.clone(),
                more: m.sessions.next_offset.is_some(),
            })
            .collect::<Vec<_>>();
        if let Some(peer) = self.pairing.confirmed_peer() {
            groups.push(MachineGroup {
                key: peer.peer_id,
                name: peer.label(),
                status: if self.remote.connected() {
                    "Online"
                } else if self.remote.connecting {
                    "Connecting…"
                } else {
                    "Offline"
                },
                active: true,
                more: self.remote.sessions.next_offset.is_some(),
                sessions: self.remote.sessions.rows.clone(),
            });
        }
        groups.sort_by(|a, b| (&a.name, &a.key).cmp(&(&b.name, &b.key)));
        groups
    }

    pub(crate) fn load_more_sessions(&mut self, cx: &mut Context<Self>) {
        self.refresh_catalog(true, cx);
        self.refresh_machines(true, cx);
    }

    pub(super) fn refresh_machines(&mut self, append: bool, cx: &mut Context<Self>) {
        let Some(path) = self.pairing_key_path() else {
            return;
        };
        let query = self.sidebar_search.read(cx).value();
        for machine in &mut self.machines {
            let Some((offset, request)) = machine.sessions.request(&query, append) else {
                continue;
            };
            let peer = machine.saved.peer.clone();
            let id = machine.saved.peer.peer_id;
            let path = path.clone();
            machine.lookup = Some(cx.spawn(async move |weak, cx| {
                if !append {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(180))
                        .await;
                }
                let result = farcaster_pairing::run(async move {
                    let key = farcaster_pairing::load_or_create_identity(&path)?;
                    let client = peer.connect(key).await?;
                    let response = client.request(request).await?;
                    Ok((client.lan_address(), response))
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
                            counts,
                            sessions,
                            machine_name,
                        },
                    )) = result
                    {
                        if let Some(addr) = addr {
                            machine.saved.peer.add_address(*addr.ip());
                        }
                        machine.saved.peer.name = machine_name;
                        machine.sessions.update(offset, sessions, counts);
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
