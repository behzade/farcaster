use std::{collections::HashSet, sync::Arc};

use farcaster_pairing::{
    DeviceId,
    sessions::{Client, RemoteRequest as Request, RemoteResponse as Response, RemoteSession},
};
use gpui::{Context, Task, Window};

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

pub(crate) struct NewChatPicker {
    pub(crate) machine: DeviceId,
    pub(crate) projects: Arc<Vec<NewChatProject>>,
    pub(crate) error: Option<String>,
    pub(crate) legacy: bool,
    pub(crate) creating: bool,
    client: Option<Arc<Client>>,
    task: Option<Task<()>>,
}

impl NewChatPicker {
    pub(crate) fn loading(&self) -> bool {
        self.task.is_some() && !self.creating
    }
}

impl SessionScreen {
    pub(crate) fn open_new_chat_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(machine) = self.machine_id() else {
            return;
        };
        if self.pairing_key_path().is_none()
            || self
                .paired_machine(machine)
                .and_then(|peer| peer.route())
                .is_none()
        {
            return;
        }
        self.dismiss_keyboard(window, cx);
        self.drawer_close = None;
        self.overlay = Overlay::NewChat;
        self.select_new_chat_machine(machine, cx);
    }

    pub(crate) fn select_new_chat_machine(&mut self, machine: DeviceId, cx: &mut Context<Self>) {
        if self.overlay != Overlay::NewChat
            || self.new_chat.as_ref().is_some_and(|picker| {
                picker.creating || (picker.machine == machine && picker.error.is_none())
            })
        {
            return;
        }
        let Some(peer) = self.paired_machine(machine).and_then(|peer| peer.route()) else {
            return;
        };
        let Some(identity) = self.pairing_key_path() else {
            return;
        };
        let existing = self
            .remote
            .client
            .as_ref()
            .filter(|client| client.machine() == machine)
            .cloned();
        let task = cx.spawn(async move |weak, cx| {
            let result = async {
                let client = match existing {
                    Some(client) => client,
                    None => farcaster_pairing::run(async move {
                        let key = farcaster_pairing::load_or_create_identity(&identity)?;
                        Client::connect(key, &peer).await.map(Arc::new)
                    })
                    .await
                    .map_err(connection_error)?,
                };
                let response = request(client.clone(), Request::Projects)
                    .await
                    .map_err(connection_error)?;
                let (projects, legacy) = match response {
                    Response::Projects { projects } => (
                        projects
                            .into_iter()
                            .map(NewChatProject::Registered)
                            .collect(),
                        false,
                    ),
                    Response::Rejected(e) if e == "Invalid request." => {
                        let response = request(
                            client.clone(),
                            Request::Catalog {
                                query: String::new(),
                                offset: 0,
                            },
                        )
                        .await
                        .map_err(connection_error)?;
                        let Response::Catalog { sessions, .. } = response else {
                            return Err("Could not load projects on this machine.".to_owned());
                        };
                        (legacy_projects(sessions), true)
                    }
                    Response::Rejected(e) => return Err(e),
                    _ => return Err("Could not load projects on this machine.".to_owned()),
                };
                Ok((client, projects, legacy))
            }
            .await;
            let _ = weak.update(cx, |screen, cx| {
                let Some(picker) = screen
                    .new_chat
                    .as_mut()
                    .filter(|picker| picker.machine == machine)
                else {
                    return;
                };
                picker.task = None;
                match result {
                    Ok((client, projects, legacy)) => {
                        picker.client = Some(client);
                        picker.projects = Arc::new(projects);
                        picker.legacy = legacy;
                    }
                    Err(error) => picker.error = Some(error),
                }
                cx.notify();
            });
        });
        self.new_chat = Some(NewChatPicker {
            machine,
            projects: Arc::default(),
            error: None,
            legacy: false,
            creating: false,
            client: None,
            task: Some(task),
        });
        cx.notify();
    }

    pub(crate) fn create_selected_chat(
        &mut self,
        machine: DeviceId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let can_switch = self.machine_id() == Some(machine) || !self.machine_busy();
        let paired = self.paired_machine(machine).is_some();
        let Some(picker) = self
            .new_chat
            .as_mut()
            .filter(|picker| picker.machine == machine)
        else {
            return;
        };
        if self.overlay != Overlay::NewChat || picker.task.is_some() || !paired {
            return;
        }
        if !can_switch {
            picker.error = Some("Wait for the current message to finish sending.".into());
            cx.notify();
            return;
        }
        let Some(client) = picker.client.clone() else {
            return;
        };
        let Some(project) = picker.projects.get(index).cloned() else {
            return;
        };
        picker.error = None;
        picker.creating = true;
        picker.task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = request(client.clone(), project.request()).await;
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
                    Ok(Response::Rejected(error)) => Err(error),
                    Ok(_) => Err("Could not create a chat on this machine.".into()),
                    Err(error) => Err(connection_error(error)),
                };
                let error = match response {
                    Ok((session, controls)) => {
                        if screen.open_created_chat(client, session, controls, window, cx) {
                            screen.close_overlays(window, cx);
                            return;
                        }
                        "Could not open this chat on the chosen machine.".to_owned()
                    }
                    Err(error) => error,
                };
                if let Some(picker) = screen.new_chat.as_mut() {
                    picker.error = Some(error);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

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
