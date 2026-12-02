#[cfg(target_os = "android")]
#[path = "new_chat_media.rs"]
mod media;
use std::{collections::HashSet, sync::Arc};

use farcaster_pairing::sessions::{Delivery, ProjectId};
use farcaster_pairing::{
    DeviceId,
    sessions::{
        ChatSetup, Client, Controls, HarnessChoice, RemoteProject, RemoteRequest as Request,
        RemoteResponse as Response, RemoteSession,
    },
};
use gpui::component::input::{InputEvent, TextareaState};
use gpui::{AppContext as _, Context, Entity, Task, Window};

use super::{
    Overlay, SessionScreen,
    remote::{connection_error, new_chat, request},
};

#[derive(Clone)]
pub(crate) enum NewChatProject {
    Registered(farcaster_pairing::sessions::RemoteProject),
    Recent(RemoteSession),
    Current,
}

impl NewChatProject {
    pub(crate) fn label(&self) -> &str {
        match self {
            Self::Registered(project) => &project.label,
            Self::Recent(session) => &session.project,
            Self::Current => "Current project",
        }
    }

    fn request(&self) -> Request {
        match self {
            Self::Registered(project) => Request::NewProjectDraft {
                project: project.id,
            },
            Self::Recent(session) => Request::NewDraft {
                from: Some(session.id),
            },
            Self::Current => Request::NewDraft { from: None },
        }
    }
}

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct ProjectPreference {
    pub(super) machine: Option<DeviceId>,
    pub(super) mode: Option<(i64, bool)>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    draft: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attempt: Option<[u8; 16]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    launch: Option<PendingLaunch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    upload: Option<[u8; 16]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recording: Option<[u8; 16]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recovered: Vec<ProjectPreference>,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PendingLaunch {
    machine: DeviceId,
    setup: ChatSetup,
}

impl ProjectPreference {
    fn has_draft(&self) -> bool {
        !self.draft.is_empty()
            || self.upload.is_some()
            || self.recording.is_some()
            || self.launch.is_some()
    }

    fn merge_previous(&mut self, mut other: Self) {
        let mode = self.mode.max(other.mode);
        let machine = self.machine.or(other.machine);
        self.recovered.append(&mut other.recovered);
        if other.has_draft() {
            if self.has_draft() {
                self.recovered.push(other);
            } else {
                other.recovered = std::mem::take(&mut self.recovered);
                *self = other;
            }
        }
        self.mode = mode;
        self.machine = machine;
    }

    fn finish_draft(&mut self, machine: DeviceId) -> Option<[u8; 16]> {
        let upload = self.upload.take();
        let next = match self.recording.take() {
            Some(recording) => Self {
                recording: Some(recording),
                ..Self::default()
            },
            None => self.recovered.pop().unwrap_or_default(),
        };
        let recovered = std::mem::take(&mut self.recovered);
        *self = Self {
            mode: self.mode,
            machine: Some(machine),
            recovered,
            ..next
        };
        upload
    }
}
struct HostProjects {
    machine: DeviceId,
    client: Arc<Client>,
    projects: Vec<NewChatProject>,
}
impl NewChatProject {
    fn key(&self, machine: DeviceId) -> String {
        match self {
            Self::Registered(p) => match &p.locations {
                Some(l) => farcaster_pairing::sessions::submission_key(l.uid.0),
                None => format!("{machine}/{:?}", p.id.local.0),
            },
            Self::Recent(s) => format!("{machine}/{}", s.project),
            Self::Current => format!("{machine}/current"),
        }
    }
}

pub(crate) struct ChatOptions {
    pub(crate) project: RemoteProject,
    pub(crate) harnesses: Vec<HarnessChoice>,
    pub(crate) harness: Option<usize>,
    pub(crate) controls: Controls,
    pub(crate) legacy: bool,
    pub(crate) directory: Option<ProjectId>,
}

pub(crate) struct NewChatPicker {
    pub(crate) options: Option<ChatOptions>,
    pub(crate) machine: DeviceId,
    pub(crate) projects: Arc<Vec<NewChatProject>>,
    pub(crate) error: Option<String>,
    pub(crate) creating: bool,
    pub(crate) recovery: Option<String>,
    hosts: Vec<HostProjects>,
    pub(crate) origins: Arc<Vec<DeviceId>>,
    pub(crate) input: Entity<TextareaState>,
    pub(crate) attachment: Option<super::DraftAttachment>,
    #[cfg(target_os = "android")]
    pub(crate) recording: bool,
    #[cfg(target_os = "android")]
    pub(crate) has_recording: bool,
    #[cfg(target_os = "android")]
    pub(crate) media_task: Option<Task<()>>,
    _input_subscription: gpui::Subscription,
    key: [u8; 16],
    remaining: usize,
    client: Option<Arc<Client>>,
    task: Option<Task<()>>,
}

impl NewChatPicker {
    pub(crate) fn media_busy(&self) -> bool {
        #[cfg(target_os = "android")]
        {
            self.media_task.is_some()
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    }

    pub(crate) fn loading(&self) -> bool {
        (self.task.is_some() && !self.creating) || (self.projects.is_empty() && self.remaining > 0)
    }

    pub(crate) fn supports_machine(&self, machine: DeviceId) -> bool {
        let Some(options) = &self.options else {
            return false;
        };
        let key = NewChatProject::Registered(options.project.clone()).key(self.machine);
        self.hosts
            .iter()
            .any(|h| h.machine == machine && h.projects.iter().any(|p| p.key(machine) == key))
    }

    fn rebuild_projects(&mut self) {
        let mut rows: Vec<_> = self
            .hosts
            .iter()
            .flat_map(|host| {
                host.projects
                    .iter()
                    .map(|p| (p.key(host.machine), host.machine, p.clone()))
            })
            .collect();
        rows.sort_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.to_string().cmp(&b.1.to_string()))
        });
        rows.dedup_by(|a, b| a.0 == b.0);
        rows.sort_by(|a, b| a.2.label().cmp(b.2.label()).then(a.0.cmp(&b.0)));
        self.origins = Arc::new(rows.iter().map(|r| r.1).collect());
        self.projects = Arc::new(rows.into_iter().map(|r| r.2).collect());
    }
}

impl SessionScreen {
    pub(crate) fn open_new_chat_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.machine_id() else {
            return;
        };
        let Some(identity) = self.pairing_key_path() else {
            return;
        };
        let Ok(key) = farcaster_pairing::sessions::submission_id() else {
            return;
        };
        let peers: Vec<_> = self
            .machine_groups()
            .into_iter()
            .filter_map(|g| {
                let id = g.key.parse().ok()?;
                Some((id, self.paired_machine(id)?.route()?))
            })
            .collect();
        self.dismiss_keyboard(window, cx);
        self.drawer_close = None;
        self.overlay = Overlay::NewChat;
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 5)
                .placeholder("Message Farcaster…")
        });
        let subscription = cx.subscribe(&input, |screen, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                #[cfg(target_os = "android")]
                crate::platform::android::refresh_ime_context();
                if let Some(picker) = &screen.new_chat
                    && let Some(options) = &picker.options
                {
                    let key =
                        NewChatProject::Registered(options.project.clone()).key(picker.machine);
                    let pref = screen.project_preferences.entry(key).or_default();
                    if pref.launch.is_none() {
                        pref.draft = input.read(cx).value().to_string();
                    }
                    screen.save();
                }
                cx.notify();
            }
        });
        self.new_chat = Some(NewChatPicker {
            machine,
            options: None,
            projects: Arc::default(),
            error: None,
            creating: false,
            recovery: None,
            hosts: Vec::new(),
            origins: Arc::default(),
            input,
            attachment: None,
            #[cfg(target_os = "android")]
            recording: false,
            #[cfg(target_os = "android")]
            has_recording: false,
            #[cfg(target_os = "android")]
            media_task: None,
            _input_subscription: subscription,
            key,
            remaining: peers.len(),
            client: None,
            task: None,
        });
        for (host, peer) in peers {
            let existing = self
                .remote
                .client
                .as_ref()
                .filter(|c| c.machine() == host)
                .cloned();
            let identity = identity.clone();
            cx.spawn(async move |weak, cx| {
                let result = async {
                    let client = match existing {
                        Some(c) => c,
                        None => farcaster_pairing::run(async move {
                            Client::connect(
                                farcaster_pairing::load_or_create_identity(&identity)?,
                                &peer,
                            )
                            .await
                            .map(Arc::new)
                        })
                        .await
                        .map_err(connection_error)?,
                    };
                    let projects = match request(client.clone(), Request::Projects)
                        .await
                        .map_err(connection_error)?
                    {
                        Response::Projects { projects } => projects
                            .into_iter()
                            .map(NewChatProject::Registered)
                            .collect(),
                        Response::Rejected(e) if e == "Invalid request." => {
                            match request(
                                client.clone(),
                                Request::Catalog {
                                    query: String::new(),
                                    offset: 0,
                                },
                            )
                            .await
                            .map_err(connection_error)?
                            {
                                Response::Catalog { sessions, .. } => legacy_projects(sessions),
                                _ => return Err("Could not load projects.".into()),
                            }
                        }
                        Response::Rejected(e) => return Err(e),
                        _ => return Err("Could not load projects.".into()),
                    };
                    Ok(HostProjects {
                        machine: host,
                        client,
                        projects,
                    })
                }
                .await;
                let _ = weak.update(cx, |screen, cx| {
                    let Some(p) = screen.new_chat.as_mut().filter(|p| p.key == key) else {
                        return;
                    };
                    p.remaining = p.remaining.saturating_sub(1);
                    match result {
                        Ok(host) => {
                            if p.options.is_none() {
                                p.error = None;
                            }
                            p.hosts.push(host);
                            p.rebuild_projects();
                            screen.sync_project_modes(cx);
                        }
                        Err(e) => {
                            if p.hosts.is_empty() {
                                p.error = Some(e);
                            }
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn sync_project_modes(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.new_chat else {
            return;
        };
        for host in &picker.hosts {
            for project in &host.projects {
                if let NewChatProject::Registered(p) = project
                    && let Some(l) = &p.locations
                {
                    let key = project.key(host.machine);
                    for previous in &l.previous_ids {
                        let previous = farcaster_pairing::sessions::submission_key(previous.0);
                        if previous != key
                            && let Some(old) = self.project_preferences.remove(&previous)
                        {
                            self.project_preferences
                                .entry(key.clone())
                                .or_default()
                                .merge_previous(old);
                        }
                    }
                    let pref = self.project_preferences.entry(key).or_default();
                    pref.mode = pref.mode.max(Some((l.mode_revision, l.new_directory)));
                }
            }
        }
        for host in &mut picker.hosts {
            for project in &mut host.projects {
                let key = project.key(host.machine);
                if let NewChatProject::Registered(p) = project
                    && let Some(l) = &mut p.locations
                    && let Some(mode) = self.project_preferences.get(&key).and_then(|p| p.mode)
                    && mode > (l.mode_revision, l.new_directory)
                {
                    let message = Request::SetupChat {
                        project: p.id,
                        setup: ChatSetup::SetMode {
                            expected_project: Some(l.uid),
                            revision: mode.0,
                            new_directory: mode.1,
                        },
                    };
                    let client = host.client.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = request(client, message).await;
                        })
                        .detach();
                    (l.mode_revision, l.new_directory) = mode;
                }
            }
        }
        if let Some(options) = &mut picker.options
            && let Some(l) = &mut options.project.locations
            && let Some((revision, mode)) = self
                .project_preferences
                .get(&farcaster_pairing::sessions::submission_key(l.uid.0))
                .and_then(|p| p.mode)
        {
            l.mode_revision = revision;
            l.new_directory = mode;
        }
        self.save();
    }

    pub(crate) fn select_new_chat_machine(&mut self, machine: DeviceId, cx: &mut Context<Self>) {
        let Some(p) = self.new_chat.as_mut().filter(|p| !p.creating) else {
            return;
        };
        let Some(opts) = &p.options else { return };
        let key = NewChatProject::Registered(opts.project.clone()).key(p.machine);
        self.configure_chat(machine, &key, cx);
    }

    fn configure_chat(&mut self, machine: DeviceId, key: &str, cx: &mut Context<Self>) {
        let Some(p) = self.new_chat.as_mut() else {
            return;
        };
        let Some(host) = p.hosts.iter().find(|h| h.machine == machine) else {
            return;
        };
        let Some(NewChatProject::Registered(project)) =
            host.projects.iter().find(|s| s.key(machine) == key)
        else {
            return;
        };
        p.task = None;
        p.client = Some(host.client.clone());
        p.machine = machine;
        p.options = Some(ChatOptions {
            project: project.clone(),
            harnesses: vec![],
            harness: None,
            controls: Controls::default(),
            legacy: false,
            directory: None,
        });
        p.recovery = self
            .project_preferences
            .get(key)
            .and_then(|p| p.launch.as_ref())
            .and_then(|l| match &l.setup {
                ChatSetup::Launch { backend, model, .. } => Some(format!("{backend} · {model}")),
                _ => None,
            });
        if p.recovery.is_none() {
            self.request_chat_options(None, false, cx);
        }
        cx.notify();
    }

    pub(crate) fn select_directory(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(p) = self.new_chat.as_mut() else {
            return;
        };
        let Some(opts) = p.options.as_mut() else {
            return;
        };
        let Some(locations) = opts.project.locations.as_mut() else {
            return;
        };
        let previous = opts.directory;
        let harness = opts.harness;
        if index >= 2 {
            opts.directory = locations.directories.get(index - 2).map(|d| d.0);
        } else {
            opts.directory = None;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64;
            let pref = self
                .project_preferences
                .entry(farcaster_pairing::sessions::submission_key(locations.uid.0))
                .or_default();
            let revision = now.max(pref.mode.map_or(0, |m| m.0).saturating_add(1));
            pref.mode = Some((revision, index == 1));
            locations.mode_revision = revision;
            locations.new_directory = index == 1;
            self.sync_project_modes(cx);
        }
        if let Some(h) = harness
            && self
                .new_chat
                .as_ref()
                .and_then(|p| p.options.as_ref())
                .and_then(|o| o.directory)
                != previous
        {
            self.request_chat_options(Some(h), false, cx);
        }
        cx.notify();
    }

    pub(crate) fn create_selected_chat(
        &mut self,
        origin: DeviceId,
        project: NewChatProject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.new_chat.as_ref() else {
            return;
        };
        let key = project.key(origin);
        let eligible = p
            .hosts
            .iter()
            .filter(|h| h.projects.iter().any(|p| p.key(h.machine) == key))
            .map(|h| h.machine)
            .collect::<Vec<_>>();
        let pending_machine = self
            .project_preferences
            .get(&key)
            .and_then(|p| p.launch.as_ref())
            .map(|l| l.machine);
        let unavailable = pending_machine.is_some_and(|m| !eligible.contains(&m));
        let machine = pending_machine
            .filter(|m| eligible.contains(m))
            .unwrap_or_else(|| {
                preferred_machine(
                    self.project_preferences.get(&key).and_then(|p| p.machine),
                    self.machine_id(),
                    origin,
                    &eligible,
                )
            });
        if matches!(project, NewChatProject::Registered(_)) {
            let input = p.input.clone();
            let text = self
                .project_preferences
                .get(&key)
                .map(|p| p.draft.clone())
                .unwrap_or_default();
            self.configure_chat(machine, &key, cx);
            if unavailable && let Some(p) = &mut self.new_chat {
                p.error=Some("Reconnect the original machine to retry, or edit the saved message to start a new launch.".into());
            }
            #[cfg(target_os = "android")]
            self.load_project_attachment(&key);
            input.update(cx, |input, cx| input.set_value(text, window, cx));
        } else if let Some(host) = p.hosts.iter().find(|h| h.machine == machine) {
            let client = host.client.clone();
            let message = project.request();
            self.new_chat.as_mut().unwrap().machine = machine;
            self.create_chat(machine, client, project, message, window, cx);
        }
    }

    pub(crate) fn edit_pending_chat(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = &mut self.new_chat else {
            return;
        };
        let Some(options) = &picker.options else {
            return;
        };
        let key = NewChatProject::Registered(options.project.clone()).key(picker.machine);
        if let Some(pref) = self.project_preferences.get_mut(&key) {
            pref.launch = None;
            pref.attempt = None;
        }
        picker.recovery = None;
        self.save();
        self.request_chat_options(None, false, cx);
    }

    pub(crate) fn show_new_chat_projects(&mut self, cx: &mut Context<Self>) {
        if let Some(picker) = self.new_chat.as_mut().filter(|p| !p.creating) {
            picker.task = None;
            picker.options = None;
            picker.recovery = None;
            picker.attachment = None;
            picker.error = None;
            cx.notify();
        }
    }

    pub(crate) fn request_chat_options(
        &mut self,
        harness: Option<usize>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.new_chat.as_mut().filter(|p| !p.creating) else {
            return;
        };
        let Some(options) = picker.options.as_mut() else {
            return;
        };
        let Some(client) = picker.client.clone() else {
            return;
        };
        let project = options.project.id;
        let setup = match harness {
            Some(i) => {
                let Some(choice) = options.harnesses.get(i) else {
                    return;
                };
                ChatSetup::Models {
                    directory: options.directory,
                    backend: choice.backend.clone(),
                    profile: choice.profile.clone(),
                    refresh,
                }
            }
            None => ChatSetup::Harnesses,
        };
        options.harness = harness;
        options.controls = Controls::default();
        picker.error = None;
        picker.task = Some(cx.spawn(async move |weak, cx| {
            let result = request(client, Request::SetupChat { project, setup }).await;
            let _ = weak.update(cx, |screen, cx| {
                let Some(picker) = screen.new_chat.as_mut() else {
                    return;
                };
                let Some(options) = picker
                    .options
                    .as_mut()
                    .filter(|o| o.project.id == project && o.harness == harness)
                else {
                    return;
                };
                picker.task = None;
                match result {
                    Ok(Response::Harnesses { choices, preferred }) if harness.is_none() => {
                        options.harnesses = choices;
                        if let Some(i) =
                            preferred.or_else(|| (options.harnesses.len() == 1).then_some(0))
                        {
                            screen.request_chat_options(Some(i), false, cx);
                        } else if options.harnesses.is_empty() {
                            picker.error = Some(
                                "No harness is available. Check Connections on the desktop.".into(),
                            );
                        }
                    }
                    Ok(Response::ChatModels(controls)) if harness.is_some() => {
                        options.controls = controls
                    }
                    Ok(Response::Rejected(e)) if harness.is_none() && e == "Invalid request." => {
                        options.legacy = true
                    }
                    Ok(Response::Rejected(e)) => picker.error = Some(e),
                    Err(e) => picker.error = Some(connection_error(e)),
                    _ => picker.error = Some("Could not load chat settings.".into()),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn select_chat_model(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(options) = self
            .new_chat
            .as_mut()
            .filter(|p| !p.creating)
            .and_then(|p| p.options.as_mut())
        else {
            return;
        };
        if let Some(model) = options.controls.models.get(index) {
            let effort = &mut options.controls.effort;
            if !model.efforts.contains(effort) {
                *effort = model.efforts.first().cloned().flatten();
            }
            options.controls.selected = Some((model.provider.clone(), model.id.clone()));
            cx.notify();
        }
    }

    pub(crate) fn select_chat_effort(&mut self, effort: Option<String>, cx: &mut Context<Self>) {
        if let Some(options) = self
            .new_chat
            .as_mut()
            .filter(|p| !p.creating)
            .and_then(|p| p.options.as_mut())
        {
            options.controls.effort = effort;
            cx.notify();
        }
    }

    pub(crate) fn open_configured_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.new_chat.as_ref().filter(|p| p.task.is_none()) else {
            return;
        };
        let Some(options) = picker.options.as_ref() else {
            return;
        };
        let Some(client) = picker.client.clone() else {
            return;
        };
        let project = NewChatProject::Registered(options.project.clone());
        let project_key = project.key(picker.machine);
        let pending = self
            .project_preferences
            .get(&project_key)
            .and_then(|p| p.launch.as_ref());
        let message = if let Some(pending) = pending {
            if pending.machine != picker.machine {
                self.new_chat.as_mut().unwrap().error =
                    Some("Reconnect the original machine to retry this launch.".into());
                cx.notify();
                return;
            }
            Request::SetupChat {
                project: options.project.id,
                setup: pending.setup.clone(),
            }
        } else if options.legacy {
            project.request()
        } else {
            let Some(h) = options.harness.and_then(|i| options.harnesses.get(i)) else {
                return;
            };
            let Some((provider, model)) = options.controls.selected.clone() else {
                return;
            };
            let backend = h.backend.clone();
            let profile = h.profile.clone();
            let effort = options.controls.effort.clone();
            let setup = if let Some(l) = &options.project.locations {
                let pref = self
                    .project_preferences
                    .entry(project.key(picker.machine))
                    .or_default();
                let Some(key) = pref
                    .attempt
                    .or_else(|| farcaster_pairing::sessions::submission_id().ok())
                else {
                    return;
                };
                pref.attempt = Some(key);
                ChatSetup::Launch {
                    expected_project: Some(l.uid),
                    key,
                    directory: options.directory,
                    backend,
                    profile,
                    provider,
                    model,
                    effort,
                    mode_revision: l.mode_revision,
                    new_directory: l.new_directory,
                }
            } else {
                ChatSetup::Create {
                    backend,
                    profile,
                    provider,
                    model,
                    effort,
                }
            };
            Request::SetupChat {
                project: options.project.id,
                setup,
            }
        };
        if (picker.input.read(cx).value().trim().is_empty() && picker.attachment.is_none())
            || picker.input.read(cx).value().len() > farcaster_pairing::sessions::MAX_PROMPT_BYTES
        {
            return;
        }
        if Some(picker.machine) != self.machine_id() && self.machine_busy() {
            if let Some(p) = &mut self.new_chat {
                p.error =
                    Some("Wait for the current send to finish before changing machines.".into());
            }
            cx.notify();
            return;
        }
        let machine = picker.machine;
        if let Request::SetupChat {
            setup: setup @ ChatSetup::Launch { .. },
            ..
        } = &message
        {
            let pref = self.project_preferences.entry(project_key).or_default();
            if pref.upload.is_some() && picker.attachment.is_none() {
                self.new_chat.as_mut().unwrap().error =
                    Some("Restore or remove the missing attachment before sending.".into());
                cx.notify();
                return;
            }
            pref.draft = picker.input.read(cx).value().to_string();
            pref.launch = Some(PendingLaunch {
                machine,
                setup: setup.clone(),
            });
        }
        self.save();
        self.create_chat(machine, client, project, message, window, cx);
    }

    pub(super) fn finish_project_handoff(
        &mut self,
        key: &str,
        machine: DeviceId,
        cx: &mut Context<Self>,
    ) {
        let pref = self.project_preferences.entry(key.into()).or_default();
        let _upload = pref.finish_draft(machine);
        // One checkpoint drops the source and records the pending text and upload.
        self.save();
        #[cfg(target_os = "android")]
        if let Some(writer) = &self.checkpoint_writer {
            let saved = writer.flush();
            let upload = _upload.and_then(|id| self.media_path(id));
            cx.background_executor()
                .spawn(async move {
                    if saved.wait().await.is_ok() {
                        if let Some(p) = upload {
                            let _ = std::fs::remove_file(p);
                        }
                    }
                })
                .detach();
        }
        #[cfg(not(target_os = "android"))]
        let _ = cx;
    }

    fn create_chat(
        &mut self,
        machine: DeviceId,
        client: Arc<Client>,
        project: NewChatProject,
        message: Request,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(picker) = self.new_chat.as_mut() else {
            return;
        };
        picker.error = None;
        let upload = picker.attachment.as_ref().map(|a| a.upload.clone());
        let text = picker
            .options
            .as_ref()
            .map(|_| picker.input.read(cx).value().to_string())
            .unwrap_or_default();
        let project_key = project.key(machine);
        let durable = matches!(
            &message,
            Request::SetupChat {
                setup: ChatSetup::Launch { .. },
                ..
            }
        );
        let saved = self.checkpoint_writer.as_ref().map(|w| w.flush());
        picker.creating = true;
        picker.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let saved = match saved {
                Some(receipt) if durable => receipt.wait().await.is_ok(),
                _ => !durable,
            };
            let result = if saved {
                request(client.clone(), message).await
            } else {
                Ok(Response::Rejected("Could not save this first message on the phone.".into()))
            };
            let _ = weak.update_in(cx, |screen, window, cx| {
                let Some(picker) = screen
                    .new_chat
                    .as_mut()
                    .filter(|picker| picker.machine == machine)
                else {
                    return;
                };
                picker.task = None;
                picker.creating = false;
                let rejected = matches!(&result, Ok(Response::Rejected(error)) if error != farcaster_pairing::sessions::DESKTOP_REQUEST_TIMEOUT);
                let response = match result {
                    Ok(Response::SessionInfo { session, controls }) => Ok((session, controls)),
                    Ok(Response::Rejected(error)) if error == "Invalid request." => {
                        match project {
                            NewChatProject::Recent(source) => {
                                Ok((new_chat(source), Default::default()))
                            }
                            _ => Err("Update Farcaster on this machine to start a project chat."
                                .to_owned()),
                        }
                    }
                    Ok(Response::Rejected(error) | Response::ApprovalRequired(error)) => Err(error),
                    Ok(_) => Err("Could not create a chat on this machine.".into()),
                    Err(error) => Err(connection_error(error)),
                };
                let error = match response {
                    Ok((session, controls)) => {
                        let id = session.id;
                        if screen.open_created_chat(client, session, controls, window, cx) {
                            if let Some(upload) = upload {
                                screen.draft_attachment = super::DraftAttachment::load(upload);
                                screen.save_draft_attachment();
                            }
                            if !text.trim().is_empty() || screen.draft_attachment.is_some() {
                                screen.composer.update(cx, |input, cx| input.set_value(text, window, cx));
                                if !screen.queue_composer(id, Delivery::Queue, Some(&project_key), window, cx) {
                                    if let Some(picker) = &mut screen.new_chat {
                                        picker.recovery = Some("Pending first message".into());
                                        picker.error = Some("The first message is still saved. Retry when the chat is ready.".into());
                                    }
                                    cx.notify();
                                    return;
                                }
                            } else {
                                screen.project_preferences.entry(project_key.clone()).or_default().machine = Some(machine);
                                screen.save();
                            }
                            screen.close_overlays(window, cx);
                            return;
                        }
                        "Could not open this chat on the chosen machine.".to_owned()
                    }
                    Err(error) => error,
                };
                if rejected && let Some(pref) = screen.project_preferences.get_mut(&project_key) {
                    pref.launch = None;
                    screen.save();
                }
                if let Some(picker) = screen.new_chat.as_mut() {
                    if durable && !rejected {
                        picker.recovery = Some("Pending first message".into());
                    } else if picker.recovery.take().is_some() {
                        screen.request_chat_options(None, false, cx);
                    }
                }
                if let Some(picker) = screen.new_chat.as_mut() {
                    picker.error = Some(error);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn preferred_machine(
    remembered: Option<DeviceId>,
    current: Option<DeviceId>,
    origin: DeviceId,
    available: &[DeviceId],
) -> DeviceId {
    [remembered, current]
        .into_iter()
        .flatten()
        .find(|m| available.contains(m))
        .unwrap_or(origin)
}

#[cfg(test)]
#[path = "new_chat_tests.rs"]
mod tests;

fn legacy_projects(sessions: Vec<RemoteSession>) -> Vec<NewChatProject> {
    let mut seen = HashSet::new();
    let mut projects = sessions
        .into_iter()
        .filter(|session| session.id.local > 0 && seen.insert(session.project.clone()))
        .map(NewChatProject::Recent)
        .collect::<Vec<_>>();
    if projects.is_empty() {
        projects.push(NewChatProject::Current);
    }
    projects
}
