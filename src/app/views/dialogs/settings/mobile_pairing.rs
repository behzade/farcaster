use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::PathBuf,
    time::Duration,
};

use farcaster_pairing::{
    ConfirmedPeer, DeviceId, Error, Invite, PairingEndpoint, Peer, PendingApproval, QrMatrix,
    RelayUrl,
    sessions::{CheckoutCatalog, PAIRING_PORT, RemoteRequest, RemoteResponse},
};
use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, RenderOnce, Styled as _, Task, Window, canvas, div, fill,
    point, prelude::FluentBuilder as _, px, rgb, size,
};
use gpui_component::{
    Disableable as _, Sizable as _, Size,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
};

use super::setting_row;
use crate::app::{
    FarcasterApp,
    agent_tasks::SETUP_RELAY,
    mobile_sessions::{
        DevicePairing, directory, fetch_relay_offer, forget_device, lan_address, machine_name,
        machines_revision, offered_relay, peer_name, relay_management, request_machine,
        save_device_name, save_machine, saved_machines, saved_peers, saved_relay_url,
        set_machine_address, share_relay, verify_relay_offer,
    },
    ui::{
        primitives::ButtonPressExt as _,
        theme::{MONO_FONT_FAMILY, theme},
    },
};

fn relay_setup_inputs() -> Result<serde_json::Value, Error> {
    let base = directory()?;
    let local = farcaster_pairing::load_or_create_identity(&base.join("device.key"))?;
    let mut peers = BTreeMap::new();
    for (device, machine) in saved_machines() {
        let label = peer_name(device)
            .or_else(|| {
                let bytes = fs::read(base.join(format!("checkouts-{device}.json"))).ok()?;
                let catalog: CheckoutCatalog = serde_json::from_slice(&bytes).ok()?;
                (!catalog.machine_name.trim().is_empty()).then_some(catalog.machine_name)
            })
            .unwrap_or_else(|| machine.label());
        peers.insert(device.to_string(), label);
    }
    for peer in saved_peers() {
        let device = peer.id();
        let id = device.to_string();
        if let Some(label) = peer_name(device) {
            peers.insert(id, label);
        } else {
            let label = format!("Paired device {}", &id[..8]);
            peers.entry(id).or_insert(label);
        }
    }
    Ok(
        serde_json::json!({"local_device_id": local.public().to_string(), "paired_devices": peers,
        "release": env!("CARGO_PKG_VERSION"), "revision": option_env!("GITHUB_SHA")}),
    )
}

pub(super) fn render(app: gpui::WeakEntity<FarcasterApp>) -> AnyElement {
    MobilePairingSection { app }.into_any_element()
}

#[derive(Default)]
enum Phase {
    #[default]
    Closed,
    Starting,
    Waiting {
        invite: Invite,
        qr: QrMatrix,
    },
    Approval {
        endpoint: PairingEndpoint,
        pending: PendingApproval,
        directory: PathBuf,
    },
    Responding,
    Joining,
    ConfirmJoin(String),
    Joined,
    Paired(Peer),
    Declined,
    Failed(String),
}

#[derive(Default)]
struct PairingUiState {
    phase: Phase,
    operation: Option<Task<()>>,
    copied: bool,
    copy_reset: Option<Task<()>>,
    peers: Vec<Peer>,
    machines: Vec<(DeviceId, ConfirmedPeer)>,
    machines_revision: u64,
    recovery: Option<(DeviceId, Task<()>)>,
    forget_error: Option<String>,
    relay_offer: Option<(DeviceId, String)>,
    relay_operation: Option<(DeviceId, Task<()>)>,
    relay_revocation: bool,
    deployment_busy: bool,
    deployment: Option<(String, String, relay_management::Deployment)>,
    pending_revocations: Vec<relay_management::PendingRevocation>,
    can_retry_revocations: bool,
    relay_url: Option<RelayUrl>,
    relay_shares: HashSet<DeviceId>,
}

impl PairingUiState {
    fn manage_deployment(&mut self, action: &'static str, cx: &mut Context<Self>) {
        if self.deployment_busy {
            return;
        }
        let (Some(alias), Some(url)) = (relay_management::saved_alias(), self.relay_url.clone())
        else {
            return;
        };
        self.deployment_busy = true;
        self.forget_error = None;
        cx.spawn(async move |entity, cx| {
            let result = farcaster_pairing::run(relay_management::deployment(
                alias.clone(),
                url.clone(),
                action,
            ))
            .await;
            let _ = entity.update(cx, |state, cx| {
                state.deployment_busy = false;
                if state.relay_url.as_ref() == Some(&url)
                    && relay_management::saved_alias().as_ref() == Some(&alias)
                {
                    match result {
                        Ok(data) => state.deployment = Some((url.to_string(), alias, data)),
                        Err(_) if action == "status" => {}
                        Err(error) => state.forget_error = Some(error.to_string()),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn retry_relay_revocations(&mut self, cx: &mut Context<Self>) {
        if self.relay_revocation || !self.can_retry_revocations {
            return;
        }
        self.relay_revocation = true;
        cx.spawn(async move |entity, cx| {
            let result = farcaster_pairing::run(relay_management::retry_revocations()).await;
            let _ = entity.update(cx, |state, cx| {
                state.relay_revocation = false;
                state.reload_revocations();
                state.forget_error = result.err().map(|error| error.to_string());
                cx.notify();
            });
        })
        .detach();
    }

    fn reload_revocations(&mut self) {
        self.pending_revocations = relay_management::pending_revocations();
        self.can_retry_revocations =
            relay_management::can_retry_revocations(&self.pending_revocations);
    }

    fn reload_relay_shares(&mut self) {
        self.relay_url = saved_relay_url().ok().flatten();
        self.relay_shares = self
            .peers
            .iter()
            .map(Peer::id)
            .filter(|&device| offered_relay(device).ok().flatten().is_some())
            .collect();
    }

    fn save_relay(
        &mut self,
        input: String,
        app: gpui::WeakEntity<FarcasterApp>,
        cx: &mut Context<Self>,
    ) {
        let previous = saved_relay_url();
        let offer = self.relay_offer.take().filter(|(_, url)| url == &input);
        if let Err(error) = &previous
            && offer.is_some()
        {
            self.relay_offer = offer;
            self.forget_error = Some(error.to_string());
            cx.notify();
            return;
        }
        if let (Ok(previous), Some((device, url))) = (&previous, &offer) {
            let Some(access) = app.upgrade().map(|app| app.read(cx).relay_access()) else {
                self.relay_offer = offer;
                return;
            };
            let previous = previous.clone();
            let device = *device;
            let url = url.clone();
            self.forget_error = None;
            let task = cx.spawn(async move |entity, cx| {
                let result = farcaster_pairing::run(verify_relay_offer(device, url, access)).await;
                let result = result.and_then(|()| {
                    if saved_relay_url()? != previous {
                        return Err(io::Error::other(
                            "Relay settings changed on this desktop. Try verifying again.",
                        )
                        .into());
                    }
                    app.update(cx, |app, cx| app.set_session_relay(&input, cx))
                        .map_err(|error| Error::Runtime(error.to_string()))?
                });
                let _ = entity.update(cx, |state, cx| {
                    state.relay_operation = None;
                    if result.is_err() {
                        state.relay_offer = offer;
                    } else {
                        state.reload_relay_shares();
                        state.reload_revocations();
                    }
                    state.forget_error = result.err().map(|error| error.to_string());
                    cx.notify();
                });
            });
            self.relay_operation = Some((device, task));
        } else {
            let result = app
                .update(cx, |app, cx| app.set_session_relay(&input, cx))
                .map_err(|error| Error::Runtime(error.to_string()))
                .and_then(|result| result);
            self.reload_relay_shares();
            self.reload_revocations();
            self.forget_error = result.err().map(|error| error.to_string());
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.operation = None;
        self.phase = Phase::Closed;
        self.copy_reset = None;
        self.copied = false;
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.close(cx);
        self.phase = Phase::Starting;
        self.operation = Some(cx.spawn(async move |weak, cx| {
            let result = async {
                let (endpoint, invite, directory) =
                    farcaster_pairing::run(open_invitation()).await?;
                let qr =
                    QrMatrix::encode(invite.to_uri().as_bytes()).ok_or(Error::InvalidInvite)?;
                if weak
                    .update(cx, |state, cx| {
                        state.phase = Phase::Waiting {
                            invite: invite.clone(),
                            qr,
                        };
                        cx.notify();
                    })
                    .is_err()
                {
                    return Ok(None);
                }
                farcaster_pairing::run(async move {
                    let pending = endpoint.accept_pairing(&invite).await?;
                    Ok(Some(Phase::Approval {
                        endpoint,
                        pending,
                        directory,
                    }))
                })
                .await
            }
            .await;
            let _ = weak.update(cx, |state, cx| {
                match result {
                    Ok(Some(phase)) => state.phase = phase,
                    Ok(None) => return,
                    Err(error) => state.phase = Phase::Failed(error.to_string()),
                }
                cx.notify();
            });
        }));
    }

    fn respond(&mut self, approval: Option<DevicePairing>, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Approval { .. }) {
            return;
        }
        let Phase::Approval {
            endpoint,
            pending,
            directory,
        } = std::mem::replace(&mut self.phase, Phase::Responding)
        else {
            unreachable!()
        };
        self.operation = Some(cx.spawn(async move |weak, cx| {
            let result = farcaster_pairing::run(async move {
                let outcome = if let Some(pairing) = approval {
                    pending
                        .approve_with(|peer| pairing.save(&directory, peer))
                        .await
                        .map(Phase::Paired)
                } else {
                    pending.deny().await.map(|()| Phase::Declined)
                };
                drop(endpoint);
                outcome
            })
            .await;
            let _ = weak.update(cx, |state, cx| {
                if matches!(result, Ok(Phase::Paired(_))) {
                    state.peers = saved_peers();
                    state.reload_relay_shares();
                    state.reload_revocations();
                }
                state.phase = result.unwrap_or_else(|error| Phase::Failed(error.to_string()));
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn join(&mut self, uri: &str, app: gpui::WeakEntity<FarcasterApp>, cx: &mut Context<Self>) {
        let invite = match Invite::from_uri(uri.trim()) {
            Ok(invite) => invite,
            Err(error) => {
                self.phase = Phase::Failed(error.to_string());
                cx.notify();
                return;
            }
        };
        self.phase = Phase::Joining;
        self.operation = Some(cx.spawn(async move |weak, cx| {
            let result = async {
                let (endpoint, pending) = farcaster_pairing::run(async move {
                    let key = farcaster_pairing::load_or_create_identity(
                        &directory()?.join("device.key"),
                    )?;
                    let endpoint = PairingEndpoint::bind_outbound(key).await?;
                    let pending = endpoint.begin_pairing(&invite).await?;
                    Ok((endpoint, pending))
                })
                .await?;
                if weak
                    .update(cx, |state, cx| {
                        state.phase = Phase::ConfirmJoin(pending.code().to_owned());
                        cx.notify();
                    })
                    .is_err()
                {
                    return Ok(None);
                }
                farcaster_pairing::run(async move {
                    let result = pending.finish().await;
                    drop(endpoint);
                    result.map(Some)
                })
                .await
            }
            .await;
            let _ = weak.update(cx, |state, cx| {
                state.phase = match result {
                    Ok(Some(peer)) => match save_machine(&peer) {
                        Ok(()) => {
                            let _ = app.update(cx, |app, cx| app.refresh_device_listener(cx));
                            state.reload_machines(machines_revision());
                            Phase::Joined
                        }
                        Err(error) => Phase::Failed(error.to_string()),
                    },
                    Ok(None) => return,
                    Err(error) => Phase::Failed(error.to_string()),
                };
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn copied(&mut self, cx: &mut Context<Self>) {
        self.copied = true;
        self.copy_reset = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = weak.update(cx, |state, cx| {
                state.copied = false;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn reload_machines(&mut self, revision: u64) {
        self.machines = saved_machines();
        self.machines_revision = revision;
        self.reload_revocations();
    }

    fn find_machine(
        &mut self,
        device: DeviceId,
        address: String,
        app: gpui::WeakEntity<FarcasterApp>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.recovery.is_some() {
            return;
        }
        self.forget_error = None;
        let relay = app
            .upgrade()
            .map(|app| app.read(cx).relay_access())
            .unwrap_or_default();
        let task = cx.spawn_in(window, async move |weak, cx| {
            let result = farcaster_pairing::run(request_machine(
                device,
                RemoteRequest::ProjectCheckouts,
                Some(address),
                relay,
            ))
            .await;
            let _ = weak.update_in(cx, |state, window, cx| {
                state.recovery = None;
                state.forget_error = result.as_ref().err().map(ToString::to_string);
                if let Ok((address, RemoteResponse::ProjectCheckouts(feed))) = result {
                    state.reload_machines(machines_revision());
                    if state.machines.iter().any(|(id, peer)| {
                        *id == device
                            && address.is_none_or(|address| peer.is_address_enabled(&address))
                    }) {
                        let _ = app.update(cx, |app, cx| {
                            app.apply_paired_project_catalog(device, address, feed, window, cx)
                        });
                    }
                }
                cx.notify();
            });
        });
        self.recovery = Some((device, task));
        cx.notify();
    }
}

async fn open_invitation() -> Result<(PairingEndpoint, Invite, PathBuf), Error> {
    let directory = directory()?;
    let identity = farcaster_pairing::load_or_create_identity(&directory.join("device.key"))?;
    let endpoint = PairingEndpoint::bind(identity, lan_address(PAIRING_PORT)?).await?;
    let invite = endpoint.invite()?;
    Ok((endpoint, invite, directory))
}

#[derive(IntoElement)]
struct MobilePairingSection {
    app: gpui::WeakEntity<FarcasterApp>,
}

impl RenderOnce for MobilePairingSection {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let revision = machines_revision();
        let state = window.use_keyed_state("settings-mobile-pairing", cx, |_, cx| {
            let mut state = PairingUiState {
                peers: saved_peers(),
                machines: saved_machines(),
                machines_revision: revision,
                ..Default::default()
            };
            state.reload_relay_shares();
            state.reload_revocations();
            state.manage_deployment("status", cx);
            state
        });
        if state.read(cx).machines_revision != revision {
            state.update(cx, |state, _| state.reload_machines(revision));
        }
        let name_input = window.use_keyed_state("pairing-machine-name", cx, |window, cx| {
            InputState::new(window, cx).default_value(machine_name())
        });
        let edit_name = name_input.clone();
        let name_state = state.clone();
        let current_relay = state.read(cx).relay_url.clone();
        let manager_key = format!(
            "pairing-relay-ssh-alias-{}",
            current_relay.as_ref().map_or("", |url| url.as_str())
        );
        let relay_input = window.use_keyed_state("pairing-relay-url", cx, |window, cx| {
            let saved = current_relay.map(|url| url.to_string()).unwrap_or_default();
            InputState::new(window, cx)
                .default_value(saved)
                .placeholder("https://relay.example.com")
        });
        let manager_input = window.use_keyed_state(manager_key, cx, |window, cx| {
            InputState::new(window, cx)
                .default_value(relay_management::saved_alias().unwrap_or_default())
                .placeholder("farcaster-relay")
        });
        let edit_manager = manager_input.clone();
        let manager_state = state.clone();
        let edit_relay = relay_input.clone();
        let relay_app = self.app.clone();
        let relay_state = state.clone();
        let setup_app = self.app.clone();
        let setup_state = state.clone();
        let model = state.read(cx);
        let relay_busy = model.relay_operation.is_some();
        let offered = model
            .relay_offer
            .as_ref()
            .is_some_and(|(_, url)| relay_input.read(cx).value().as_ref() == url.as_str());
        let expanded = !matches!(model.phase, Phase::Closed);
        let toggle_state = state.clone();
        let join_app = self.app.clone();
        let join_state = state.clone();

        div()
            .debug_selector(|| "settings-mobile-pairing".into())
            .flex()
            .flex_col()
            .gap(theme().space.sm)
            .child(
                setting_row("Device pairing", "Connect Farcaster devices on your local network.")
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(theme().space.sm)
                            .child(
                                pairing_button(
                                    "toggle-mobile-pairing-qr",
                                    if expanded { "Close" } else { "Pair device…" },
                                )
                                .on_press(true, move |_, cx| {
                                    toggle_state.update(cx, |state, cx| {
                                        if matches!(state.phase, Phase::Closed) {
                                            state.start(cx);
                                        } else {
                                            state.close(cx);
                                        }
                                    });
                                }),
                            )
                            .when(!expanded, |buttons| {
                                buttons.child(pairing_button("join-machine", "Join from clipboard").on_press(true, move |_, cx| {
                                    let uri = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
                                    join_state.update(cx, |state, cx| state.join(&uri, join_app.clone(), cx));
                                }))
                            }),
                    ),
            )
            .child(
                setting_row("Machine name", "Shown to paired devices in their session list.")
                    .child(field_controls()
                        .child(pairing_field("machine-name-field", "Machine name", &name_input))
                        .child(pairing_button("save-machine-name", "Save").on_press(true, move |_, cx| {
                            let result = save_device_name("machine-name", &edit_name.read(cx).value());
                            name_state.update(cx, |state, cx| {
                                state.forget_error = result.err().map(|e| e.to_string());
                                cx.notify();
                            });
                        })))
            )
            .child(
                setting_row("Relay URL", "Use the same URL on each paired device for connections away from your local network.")
                    .child(field_controls()
                        .child(pairing_field("relay-url-field", "Relay URL", &relay_input))
                        .child(pairing_button("save-relay-url", if offered { "Verify and save" } else { "Save" }).disabled(relay_busy).on_press(!relay_busy, move |_, cx| {
                            let url = edit_relay.read(cx).value().to_string();
                            relay_state.update(cx, |state, cx| {
                                state.save_relay(url, relay_app.clone(), cx);
                            });
                        }))
                        .child(pairing_button("setup-relay", "Set up relay…").on_press(true, move |window, cx| {
                            let result = relay_setup_inputs().and_then(|inputs| {
                                setup_app.update(cx, |app, cx| {
                                    app.start_agent_task(&SETUP_RELAY, inputs, window, cx)
                                }).map_err(|error| Error::Runtime(error.to_string()))??;
                                Ok(())
                            });
                            if let Err(error) = result {
                                setup_state.update(cx, |state, cx| {
                                    state.forget_error = Some(error.to_string());
                                    cx.notify();
                                });
                            }
                        })))
            )
            .when(expanded, |section| {
                section.child(
                    div()
                        .debug_selector(|| "mobile-pairing-card".into())
                        .p(theme().space.md)
                        .rounded(theme().radius)
                        .bg(theme().colors.surface)
                        .border(theme().border)
                        .border_color(theme().colors.border)
                        .child(render_phase(model, state.clone(), self.app.clone())),
                )
            })
            .when(model.relay_url.is_some(), |section| {
                section.child(setting_row("Relay management", "OpenSSH host alias for the relay operator or revocation key")
                    .child(field_controls()
                        .child(pairing_field("relay-ssh-alias", "SSH host alias", &manager_input))
                        .child(pairing_button("save-relay-manager", "Save SSH host").disabled(model.relay_revocation).on_press(!model.relay_revocation, move |_, cx| {
                            let input = edit_manager.read(cx).value().to_string();
                            manager_state.update(cx, |state, cx| {
                                state.forget_error = relay_management::save_alias(&input).err().map(|error| error.to_string());
                                state.reload_revocations();
                                cx.notify();
                            });
                        }))))
            })
            .when_some(relay_management::saved_alias(), |section, alias| {
                let info = model.deployment.as_ref().filter(|(url, name, _)| {
                    name == &alias && model.relay_url.as_ref().is_some_and(|relay| relay.as_str() == url)
                }).map(|(_, _, data)| data);
                let action = |id, label, verb| {
                    let state = state.clone();
                    pairing_button(id, label).disabled(model.deployment_busy).on_press(!model.deployment_busy, move |_, cx| {
                        state.update(cx, |state, cx| state.manage_deployment(verb, cx));
                    })
                };
                section.child(setting_row("Relay updates", "Check the version installed on the server")
                    .child(field_controls()
                        .when_some(info, |row, data| {
                            let available = data.available.as_deref().unwrap_or("unknown");
                            row.child(format!("Installed {} · Available {available}", data.installed))
                                .when(data.upgrade, |row| row.child(action("upgrade-relay", "Upgrade", "upgrade")))
                                .child(if data.automatic { action("relay-auto-off", "Turn off automatic updates", "auto-off") }
                                    else { action("relay-auto-on", "Apply automatically", "auto-on") })
                        })
                        .child(action("check-relay", if model.deployment_busy { "Working…" } else { "Check for updates" }, "check"))))
            })
            .when(!model.pending_revocations.is_empty(), |section| {
                section.child(relay_removal_settings(model, &state))
            })
            .children(model.peers.iter().map(|peer| {
                let device = peer.id();
                let sharing_state = state.clone();
                let shared = model.relay_shares.contains(&device);
                let id = device.to_string();
                let name = peer_name(device).unwrap_or_else(|| "Paired device".into());
                setting_row(
                    format!("{name} · {} · {}", peer.address(), &id[..8]),
                    "Paired device",
                )
                .id(id)
                .when(model.relay_url.is_some(), |row| {
                    row.child(pairing_button("share-relay", if shared { "Stop sharing URL" } else { "Share relay" })
                        .on_press(true, move |_, cx| {
                            sharing_state.update(cx, |state, cx| {
                                let result = share_relay(device, !shared);
                                if result.is_ok() {
                                    state.reload_relay_shares();
                                }
                                state.forget_error = result.err().map(|error| error.to_string());
                                cx.notify();
                            });
                        }))
                })
                .child(forget_button("forget-paired-device", device, state.clone(), self.app.clone()))
            }))
            .children(model.machines.iter().map(|(device, peer)| {
                LinkedMachine {
                    device: *device,
                    peer: peer.clone(),
                    state: state.clone(),
                    app: self.app.clone(),
                    recovering: model.recovery.is_some(),
                    relay_busy,
                    relay_input: relay_input.clone(),
                }
            }))
            .children(model.forget_error.iter().map(|error| div().child(error.clone())))
    }
}

fn relay_removal_settings(model: &PairingUiState, state: &Entity<PairingUiState>) -> gpui::Div {
    let enabled = !model.relay_revocation;
    let can_retry = enabled && model.can_retry_revocations;
    let retry = state.clone();
    setting_row(
        "Relay removal pending",
        "Remove these devices from the VPS allowlist.",
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .gap(theme().space.sm)
            .children(model.pending_revocations.iter().map(|item| {
                let pending = item.clone();
                let dismiss = state.clone();
                div()
                    .id(format!("relay-removal-{}-{}", item.url, item.device))
                    .child(
                        field_controls()
                            .w_full()
                            .child(
                                div()
                                    .min_w_0()
                                    .max_w_full()
                                    .overflow_hidden()
                                    .child(format!("{} · {}", item.url, item.device)),
                            )
                            .child(
                                pairing_button("dismiss-relay-removal", "Dismiss")
                                    .accessibility_label(format!(
                                        "Dismiss relay removal for {} from {}",
                                        item.device, item.url
                                    ))
                                    .disabled(!enabled)
                                    .on_press(enabled, move |_, cx| {
                                        dismiss.update(cx, |state, cx| {
                                            state.forget_error =
                                                relay_management::dismiss_revocation(&pending)
                                                    .err()
                                                    .map(|error| error.to_string());
                                            state.reload_revocations();
                                            cx.notify();
                                        })
                                    }),
                            ),
                    )
            }))
            .child(
                pairing_button("retry-relay-removal", "Retry removal")
                    .disabled(!can_retry)
                    .on_press(can_retry, move |_, cx| {
                        retry.update(cx, |state, cx| {
                            state.forget_error = None;
                            state.reload_revocations();
                            state.retry_relay_revocations(cx);
                            cx.notify();
                        })
                    }),
            ),
    )
}

#[derive(gpui::IntoElement)]
struct LinkedMachine {
    device: DeviceId,
    peer: ConfirmedPeer,
    state: Entity<PairingUiState>,
    app: gpui::WeakEntity<FarcasterApp>,
    recovering: bool,
    relay_busy: bool,
    relay_input: Entity<gpui_component::input::InputState>,
}

impl RenderOnce for LinkedMachine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let device = self.device;
        let address = window.use_keyed_state(format!("find-address-{device}"), cx, |window, cx| {
            InputState::new(window, cx).placeholder("LAN IPv4 address")
        });
        let find_input = address.clone();
        let find_state = self.state.clone();
        let find_app = self.app.clone();
        let can_find = !self.recovering;
        let offer_state = self.state.clone();
        let offer_app = self.app.clone();
        let relay_input = self.relay_input;

        div()
            .id(format!("machine-{device}"))
            .flex()
            .flex_col()
            .gap(theme().space.sm)
            .child(
                setting_row(
                    format!("{} · {}", self.peer.addresses[0], &device.to_string()[..8]),
                    "Linked project catalog",
                )
                .child(
                    pairing_button("fetch-relay-offer", "Get shared relay")
                        .disabled(self.relay_busy)
                        .on_press(!self.relay_busy, move |window, cx| {
                            let Some(access) =
                                offer_app.upgrade().map(|app| app.read(cx).relay_access())
                            else {
                                return;
                            };
                            let relay_input = relay_input.clone();
                            offer_state.update(cx, |state, cx| {
                                state.forget_error = None;
                                let task = cx.spawn_in(window, async move |entity, cx| {
                                    let result =
                                        farcaster_pairing::run(fetch_relay_offer(device, access))
                                            .await;
                                    let _ = entity.update_in(cx, |state, window, cx| {
                                        state.relay_operation = None;
                                        match result {
                                            Ok(url) => {
                                                relay_input.update(cx, |input, cx| {
                                                    input.set_value(url.clone(), window, cx)
                                                });
                                                state.relay_offer = Some((device, url));
                                            }
                                            Err(error) => {
                                                state.forget_error = Some(error.to_string())
                                            }
                                        }
                                        cx.notify();
                                    });
                                });
                                state.relay_operation = Some((device, task));
                                cx.notify();
                            });
                        }),
                )
                .child(forget_button(
                    "forget-linked-machine",
                    device,
                    self.state.clone(),
                    self.app.clone(),
                )),
            )
            .children(self.peer.addresses.iter().map(|&ip| {
                let enabled = self.peer.is_address_enabled(&ip);
                let state = self.state.clone();
                let app = self.app.clone();
                setting_row(ip.to_string(), "").id(ip.to_string()).child(
                    pairing_button(
                        "toggle-lan-address",
                        if enabled { "Disable" } else { "Enable" },
                    )
                    .debug_selector(move || format!("linked-address-{ip}"))
                    .on_press(true, move |window, cx| {
                        state.update(cx, |state, cx| {
                            match set_machine_address(device, ip, !enabled) {
                                Ok(()) => {
                                    state.reload_machines(machines_revision());
                                    state.forget_error = None;
                                    if enabled {
                                        let _ = app.update(cx, |app, cx| {
                                            app.linked_address_disabled(device, ip, window, cx)
                                        });
                                    }
                                }
                                Err(error) => state.forget_error = Some(error.to_string()),
                            }
                            cx.notify();
                        });
                    }),
                )
            }))
            .child(
                div()
                    .flex()
                    .gap(theme().space.sm)
                    .child(Input::new(&address))
                    .child(
                        pairing_button("find-linked-machine", "Find machine")
                            .disabled(!can_find)
                            .on_press(can_find, move |window, cx| {
                                let address = find_input.read(cx).value().to_string();
                                find_state.update(cx, |state, cx| {
                                    state.find_machine(
                                        device,
                                        address,
                                        find_app.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            }),
                    ),
            )
    }
}

fn render_phase(
    state: &PairingUiState,
    entity: Entity<PairingUiState>,
    app: gpui::WeakEntity<FarcasterApp>,
) -> AnyElement {
    match &state.phase {
        Phase::Closed => div().into_any_element(),
        Phase::Starting => div()
            .child("Opening the pairing connection…")
            .into_any_element(),
        Phase::Waiting { invite, qr } => {
            let uri = invite.to_uri();
            let copy = entity.clone();
            div()
                .flex()
                .items_start()
                .gap(theme().space.md)
                .child(render_qr_card(Some(qr.clone())))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(theme().space.sm)
                        .child("Scan this QR code or paste the pairing URL on the other device.")
                        .child(
                            div()
                                .font_family(MONO_FONT_FAMILY)
                                .text_size(theme().type_scale.caption)
                                .child(invite.address().to_string()),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(theme().space.sm)
                                .child(
                                    pairing_button(
                                        "copy-pairing-url",
                                        if state.copied { "Copied" } else { "Copy URL" },
                                    )
                                    .on_press(
                                        true,
                                        move |_, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                uri.clone(),
                                            ));
                                            copy.update(cx, |state, cx| state.copied(cx));
                                        },
                                    ),
                                )
                                .child(new_invite_button(entity, "New QR")),
                        ),
                )
                .into_any_element()
        }
        Phase::Approval { pending, .. } => {
            let decline = entity.clone();
            div()
                .flex()
                .flex_col()
                .items_start()
                .gap(theme().space.sm)
                .child("Check that the other device shows the same code. Approval lets that device read and send messages to your sessions.")
                .child(
                    div()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(theme().type_scale.display)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(pending.code().to_owned()),
                )
                .child(
                    div().flex().gap(theme().space.sm)
                        .child(pairing_button("approve-device", "Approve")
                            .on_press(true, move |_, cx| {
                                if let Ok(pairing) = app.update(cx, |app, cx| app.device_pairing(cx)) {
                                    entity.update(cx, |state, cx| state.respond(Some(pairing), cx));
                                }
                            }))
                        .child(pairing_button("decline-device", "Decline")
                            .on_press(true, move |_, cx| decline.update(cx, |state, cx| state.respond(None, cx)))),
                )
                .into_any_element()
        }
        Phase::Responding => div()
            .child("Sending the pairing decision…")
            .into_any_element(),
        Phase::Joining => div().child("Connecting to the machine…").into_any_element(),
        Phase::ConfirmJoin(code) => div()
            .flex()
            .flex_col()
            .gap(theme().space.sm)
            .child("Check that the other machine shows the same code, then approve there.")
            .child(
                div()
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(theme().type_scale.display)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(code.clone()),
            )
            .into_any_element(),
        Phase::Joined => div()
            .child("Machine linked. Its checkouts are available in Projects.")
            .into_any_element(),
        Phase::Paired(peer) => {
            pairing_result(format!("Device paired · {}", peer.address()), entity)
        }
        Phase::Declined => pairing_result("Pairing declined".to_owned(), entity),
        Phase::Failed(error) => pairing_result(error.clone(), entity),
    }
}

fn pairing_result(message: String, entity: Entity<PairingUiState>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_start()
        .gap(theme().space.sm)
        .child(message)
        .child(new_invite_button(entity, "New QR"))
        .into_any_element()
}

fn field_controls() -> gpui::Div {
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(theme().space.sm)
}

fn pairing_field(id: &'static str, label: &'static str, input: &Entity<InputState>) -> gpui::Div {
    div()
        .debug_selector(move || id.into())
        .w(theme().size(280.0))
        .max_w_full()
        .child(Input::new(input).aria_label(label).w_full())
}

fn forget_button(
    id: &'static str,
    device: DeviceId,
    state: Entity<PairingUiState>,
    app: gpui::WeakEntity<FarcasterApp>,
) -> Button {
    pairing_button(id, "Forget").on_press(true, move |_, cx| {
        state.update(cx, |state, cx| {
            state.forget_error = forget_device(device).err().map(|error| error.to_string());
            state.peers = saved_peers();
            state.reload_machines(machines_revision());
            state.reload_relay_shares();
            if !state.peers.iter().any(|peer| peer.id() == device)
                && matches!(&state.phase, Phase::Paired(peer) if peer.id() == device)
            {
                state.phase = Phase::Closed;
            }
            if !state.machines.iter().any(|(id, _)| *id == device) {
                if state.recovery.as_ref().is_some_and(|(id, _)| *id == device) {
                    state.recovery = None;
                }
                if state
                    .relay_offer
                    .as_ref()
                    .is_some_and(|(id, _)| *id == device)
                {
                    state.relay_offer = None;
                }
                if state
                    .relay_operation
                    .as_ref()
                    .is_some_and(|(id, _)| *id == device)
                {
                    state.relay_operation = None;
                }
                let _ = app.update(cx, |app, cx| {
                    app.remove_project_catalog_machine(device);
                    app.refresh_device_listener(cx);
                });
            }
            cx.notify();
        });
    })
}

fn pairing_button(id: &'static str, label: &'static str) -> Button {
    Button::new(id)
        .debug_selector(move || id.into())
        .label(label)
        .with_size(Size::Small)
        .secondary()
}

fn new_invite_button(entity: Entity<PairingUiState>, label: &'static str) -> Button {
    pairing_button("rotate-pairing-key", label).on_press(true, move |_, cx| {
        entity.update(cx, |state, cx| state.start(cx))
    })
}

fn render_qr_card(qr: Option<QrMatrix>) -> AnyElement {
    let qr_size = px(184.0);
    div()
        .debug_selector(|| "mobile-pairing-qr-canvas".into())
        .flex_none()
        .size(qr_size)
        .p(px(10.0))
        .rounded(theme().size(8.0))
        .bg(rgb(0xffffff))
        .border(theme().border)
        .border_color(theme().colors.border)
        .child(
            canvas(
                |bounds, _, _| bounds,
                move |bounds, _, window, _| {
                    let Some(matrix) = &qr else {
                        return;
                    };
                    let dim = matrix.size();
                    if dim == 0 {
                        return;
                    }
                    let side = f32::from(bounds.size.width.min(bounds.size.height));
                    let quiet = 4usize;
                    let total = (dim + quiet * 2) as f32;
                    let cell = (side / total).floor().max(1.0);
                    let drawn = cell * total;
                    let offset_x = f32::from(bounds.origin.x) + ((side - drawn) / 2.0).floor();
                    let offset_y = f32::from(bounds.origin.y) + ((side - drawn) / 2.0).floor();
                    let dark = rgb(0x111315);

                    for row in 0..dim {
                        for col in 0..dim {
                            if matrix.get(row, col) {
                                let x = offset_x + (col + quiet) as f32 * cell;
                                let y = offset_y + (row + quiet) as f32 * cell;
                                window.paint_quad(fill(
                                    Bounds::new(point(px(x), px(y)), size(px(cell), px(cell))),
                                    dark,
                                ));
                            }
                        }
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "mobile_pairing_tests.rs"]
mod tests;
