use std::{collections::HashSet, path::PathBuf, time::Duration};

use farcaster_chat_ui::list::TranscriptListState;
use farcaster_pairing::{Error as PairingError, Invite, PairingEndpoint};
use farcaster_sessions::ComposerSnapshot;

use gpui::component::input::{InputEvent, InputState, TextareaState};
use gpui::{App, AppContext, Context, Entity, Subscription, Task, Window};

use crate::views::theme::{MobileTheme, find_theme};

mod attachment;
pub(crate) use attachment::DraftAttachment;
mod checkout;
mod checkpoint;
mod drafts;
mod machines;
mod state_writer;
pub(crate) use machines::MachineGroup;
mod new_chat;
pub(crate) use new_chat::NewChatPicker;
pub(crate) mod pairing;
mod questions;
mod remote;
pub(crate) use remote::PendingPrompt;
mod row_swipe;
#[cfg(target_os = "android")]
pub(crate) mod scroll_trace;
mod shell;
mod transcript;
mod voice;
pub(crate) use voice::{VoiceAction, VoiceRow};

use checkpoint::{Checkpoint, LegacyDraft};
pub(crate) use pairing::{ConfirmedPeer, PairingStatus};
pub(crate) use transcript::Disclosure;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SettingsTab {
    Connection,
    Appearance,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Overlay {
    None,
    Drawer,
    DrawerClosing(Option<SettingsTab>),
    Settings(SettingsTab),
    NewChat,
    Checkout,
    CheckoutDiff,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) enum DictationStatus {
    Recording,
    Saving,
}

const COMPOSER_PLACEHOLDER: &str = "Message Farcaster…";

pub(crate) const DRAWER_ANIMATION: Duration = Duration::from_millis(220);

pub(crate) struct SessionScreen {
    remote: remote::Remote,
    theme: &'static MobileTheme,
    rows: TranscriptListState,
    #[cfg(target_os = "android")]
    scroll_trace: scroll_trace::ScrollTrace,
    rendered_following_tail: bool,
    transcript_rows: transcript::TranscriptRows,
    composer: Entity<TextareaState>,
    question_form: Option<questions::QuestionForm>,
    drafts: drafts::Drafts,
    draft_attachment: Option<attachment::DraftAttachment>,
    #[cfg(target_os = "android")]
    attachment_task: Option<Task<()>>,
    composer_focused: bool,
    #[cfg(target_os = "android")]
    keyboard_target: attachment::KeyboardTarget,
    dictation: Option<Task<()>>,
    voice: voice::VoiceMessages,
    dictation_status: Option<DictationStatus>,
    foreground: bool,
    sidebar_search: Entity<TextareaState>,
    pairing_input: Entity<TextareaState>,
    pairing: PairingStatus,
    machines: Vec<machines::Machine>,
    group_sessions_by_project: bool,
    machine_name: Entity<InputState>,
    machine_address: Entity<InputState>,
    device_name: String,
    device_name_input: Entity<InputState>,
    pairing_error: Option<String>,
    pairing_task: Option<Task<()>>,
    #[cfg(target_os = "android")]
    scan_task: Option<Task<()>>,
    expanded: HashSet<Disclosure>,
    overlay: Overlay,
    project_preferences: std::collections::HashMap<String, new_chat::ProjectPreference>,
    new_chat: Option<NewChatPicker>,
    drawer_close: Option<Task<()>>,
    drawer_error: Option<(farcaster_pairing::sessions::MachineSessionId, String)>,
    drawer_swipe: Option<gpui::Pixels>,
    settings_swipe: Option<gpui::Pixels>,
    settings_open_id: usize,
    checkpoint_path: Option<PathBuf>,
    checkpoint_writer: Option<state_writer::StateWriter<Checkpoint>>,
    legacy_draft: Option<LegacyDraft>,
    #[cfg(target_os = "android")]
    android_insets: Option<gpui::Edges<i32>>,
    _subscriptions: Vec<Subscription>,
}

impl SessionScreen {
    pub(crate) fn machine_id(&self) -> Option<farcaster_pairing::DeviceId> {
        self.pairing.confirmed_peer()?.device_id()
    }

    pub(crate) fn remote_selected_key(
        &self,
    ) -> Option<farcaster_pairing::sessions::MachineSessionId> {
        self.remote.selected.as_ref().map(|s| s.id)
    }

    pub(crate) fn new(
        checkpoint_path: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut checkpoint = Checkpoint::load(checkpoint_path.as_deref());
        let mut legacy_draft = checkpoint.take_legacy_draft();
        let voice = voice::VoiceMessages::load(checkpoint_path.as_deref());

        let theme = find_theme(&checkpoint.theme);
        theme.install(cx);

        let rows = TranscriptListState::new();
        rows.set_bottom_alignment();
        rows.scroll_to_end();
        let scroll_screen = cx.entity().downgrade();
        rows.set_scroll_handler(move |is_following, _, cx| {
            if scroll_screen
                .upgrade()
                .is_some_and(|screen| screen.read(cx).rendered_following_tail != is_following)
            {
                let screen = scroll_screen.clone();
                cx.defer(move |cx| {
                    let _ = screen.update(cx, |_, cx| cx.notify());
                });
            }
        });
        let screen = cx.entity().downgrade();
        rows.set_history_handler(move |window, cx| {
            let screen = screen.clone();
            window.defer(cx, move |_, cx| {
                let _ = screen.update(cx, |screen, cx| screen.load_earlier(cx));
            });
        });

        let sidebar_search = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 1)
                .placeholder("Search sessions")
        });
        let pairing = checkpoint
            .authenticated_peer
            .and_then(ConfirmedPeer::validate)
            .map(PairingStatus::Paired)
            .unwrap_or_default();
        let device_name = if checkpoint.device_name.is_empty() {
            "Android".to_owned()
        } else {
            checkpoint.device_name
        };
        let device_name_input =
            cx.new(|cx| InputState::new(window, cx).default_value(device_name.clone()));
        let machines = machines::restore(checkpoint.machines, pairing.confirmed_peer());
        let machine_name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Machine name")
                .default_value(
                    pairing
                        .confirmed_peer()
                        .map(ConfirmedPeer::label)
                        .unwrap_or_default(),
                )
        });
        let owner = pairing.confirmed_peer().and_then(ConfirmedPeer::device_id);
        let restore = owner.and_then(|owner| checkpoint.remote_session_id?.resolve(owner));
        let drafts = drafts::open(
            checkpoint_path.as_deref(),
            pairing.confirmed_peer(),
            restore,
            &mut legacy_draft,
        );
        let draft = drafts.current();
        let selection = draft.restore_range();
        let composer = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx)
                .auto_grow(1, 5)
                .placeholder(COMPOSER_PLACEHOLDER)
                .default_value(draft.text);
            input.set_selected_range(selection, cx);
            input
        });
        let draft_attachment = drafts.current_upload().and_then(DraftAttachment::load);
        let pairing_input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 2)
                .placeholder("farcaster://pair?v=1&host=192.168.1.42:7433&peer=…&key=…")
        });

        let draft_sub = cx.subscribe(&composer, |this, _, event, cx| match event {
            InputEvent::Change => {
                #[cfg(target_os = "android")]
                crate::platform::android::refresh_ime_context();
                this.capture_draft(cx);
                cx.notify();
            }
            InputEvent::Focus => {
                this.composer_focused = true;
                this.refresh_keyboard_target();
                cx.notify();
            }
            InputEvent::Blur => {
                this.composer_focused = false;
                this.refresh_keyboard_target();
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {}
        });
        let search_sub = cx.subscribe(&sidebar_search, |screen, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                #[cfg(target_os = "android")]
                crate::platform::android::refresh_ime_context();
                screen.refresh_catalog(false, cx);
                screen.refresh_machines(false, cx);
                cx.notify();
            }
        });
        let pairing_sub = cx.subscribe(&pairing_input, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                #[cfg(target_os = "android")]
                crate::platform::android::refresh_ime_context();
                this.pairing_error = None;
                cx.notify();
            }
        });

        let mut screen = Self {
            remote: remote::Remote::new(
                owner,
                restore,
                checkpoint.desktop_draft,
                checkpoint.pending_prompts,
            ),
            theme,
            rows,
            #[cfg(target_os = "android")]
            scroll_trace: scroll_trace::ScrollTrace::default(),
            rendered_following_tail: true,
            transcript_rows: transcript::TranscriptRows::default(),
            composer,
            question_form: None,
            drafts,
            draft_attachment,
            #[cfg(target_os = "android")]
            attachment_task: None,
            composer_focused: false,
            #[cfg(target_os = "android")]
            keyboard_target: Default::default(),
            dictation: None,
            voice,
            dictation_status: None,
            foreground: true,
            sidebar_search,
            pairing_input,
            pairing,
            machines,
            group_sessions_by_project: checkpoint.group_sessions_by_project,
            machine_name,
            machine_address: cx.new(|cx| InputState::new(window, cx).placeholder("LAN IP address")),
            device_name,
            device_name_input,
            pairing_error: None,
            pairing_task: None,
            #[cfg(target_os = "android")]
            scan_task: None,
            expanded: HashSet::new(),
            overlay: Overlay::None,
            project_preferences: checkpoint.project_preferences,
            new_chat: None,
            drawer_close: None,
            drawer_error: None,
            drawer_swipe: None,
            settings_swipe: None,
            settings_open_id: 0,
            checkpoint_writer: checkpoint_path.clone().map(|path| {
                state_writer::StateWriter::new(move |snapshot: &Checkpoint| snapshot.save(&path))
            }),
            checkpoint_path,
            legacy_draft,
            #[cfg(target_os = "android")]
            android_insets: None,
            _subscriptions: vec![draft_sub, search_sub, pairing_sub],
        };

        #[cfg(target_os = "android")]
        {
            // Checkout and New Chat also change the overlay from their own modules.
            let mut back_enabled = false;
            screen
                ._subscriptions
                .push(cx.observe_self(move |screen, _| {
                    screen.sync_overlay_back(&mut back_enabled);
                }));
        }
        #[cfg(target_os = "android")]
        for input in [
            screen.machine_name.clone(),
            screen.device_name_input.clone(),
        ] {
            screen
                ._subscriptions
                .push(cx.subscribe(&input, |_, _, event, _| {
                    if matches!(event, InputEvent::Change) {
                        crate::platform::android::refresh_ime_context();
                    }
                }));
        }
        screen.connect_paired(cx);
        screen
    }

    #[cfg(target_os = "android")]
    pub(crate) fn set_android_insets(&mut self, insets: gpui::Edges<i32>, cx: &mut Context<Self>) {
        if self.android_insets != Some(insets) {
            self.android_insets = Some(insets);
            cx.notify();
        }
    }

    pub(crate) fn dismiss_keyboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.blur(cx);
        self.composer_focused = false;
        #[cfg(target_os = "android")]
        window.dismiss_virtual_keyboard();
    }

    pub(crate) fn set_session_grouping(&mut self, grouped: bool, cx: &mut Context<Self>) {
        self.group_sessions_by_project = grouped;
        self.save();
        cx.notify();
    }

    #[cfg(target_os = "android")]
    fn sync_overlay_back(&self, back_enabled: &mut bool) {
        let enabled = self.overlay != Overlay::None;
        if *back_enabled != enabled {
            *back_enabled = enabled;
            crate::platform::android::set_overlay_back(enabled);
        }
    }

    #[cfg(target_os = "android")]
    pub(crate) fn close_overlays_from_system_back(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_overlays(window, cx);
    }

    pub(crate) fn close_overlays(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.overlay {
            Overlay::None => return,
            Overlay::Drawer => return self.close_drawer(None, window, cx),
            Overlay::Checkout | Overlay::CheckoutDiff => {
                self.dismiss_keyboard(window, cx);
                return self.checkout_back(cx);
            }
            Overlay::DrawerClosing(_) => self.drawer_close = None,
            Overlay::Settings(_) => self.settings_swipe = None,
            Overlay::NewChat => {
                if self
                    .new_chat
                    .as_ref()
                    .is_some_and(|picker| picker.creating || picker.media_busy())
                {
                    return;
                }
                self.new_chat = None;
            }
        }
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::None;
        cx.notify();
    }

    pub(crate) fn swipe_drawer(
        &mut self,
        event: &gpui::ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.source != gpui::ScrollSource::Touch {
            return;
        }
        let opening = self.overlay == Overlay::None;
        let delta = event.delta.pixel_delta(gpui::px(1.));
        let toward = if opening { delta.x } else { -delta.x };
        match event.touch_phase {
            gpui::TouchPhase::Started => {
                self.drawer_swipe = (toward > delta.y.abs()
                    && (!opening || event.position.x <= gpui::px(64.)))
                .then_some(gpui::px(0.));
            }
            gpui::TouchPhase::Ended | gpui::TouchPhase::Cancelled => {
                self.drawer_swipe = None;
                return;
            }
            gpui::TouchPhase::Moved => {}
        }
        if let Some(distance) = &mut self.drawer_swipe {
            *distance += toward;
            if *distance >= gpui::px(48.) {
                self.drawer_swipe = None;
                if opening {
                    self.open_drawer(window, cx);
                } else if self.overlay == Overlay::Drawer {
                    self.close_overlays(window, cx);
                }
            }
            cx.stop_propagation();
        }
    }

    pub(crate) fn open_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.drawer_close = None;
        self.drawer_error = None;
        self.overlay = Overlay::Drawer;
        self.refresh_catalog(false, cx);
        self.refresh_machines(false, cx);
        cx.notify();
    }

    fn close_drawer(
        &mut self,
        settings: Option<SettingsTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_keyboard(window, cx);
        let destination = settings.map_or(Overlay::None, Overlay::Settings);
        if cx.reduce_motion() {
            self.overlay = destination;
        } else {
            self.overlay = Overlay::DrawerClosing(settings);
            self.drawer_close = Some(cx.spawn(async move |screen, cx| {
                cx.background_executor().timer(DRAWER_ANIMATION).await;
                let _ = screen.update(cx, |screen, cx| {
                    screen.drawer_close = None;
                    screen.overlay = destination;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(crate) fn open_settings(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_swipe = None;
        if !matches!(self.overlay, Overlay::Settings(_)) {
            self.settings_open_id += 1;
        }
        self.pairing_error = None;
        if let Some(peer) = self.pairing.confirmed_peer() {
            self.machine_name
                .update(cx, |input, cx| input.set_value(peer.label(), window, cx));
            if let Some(address) = peer.addresses.first() {
                self.machine_address.update(cx, |input, cx| {
                    input.set_value(address.to_string(), window, cx)
                });
            }
        }
        if self.overlay == Overlay::Drawer {
            self.close_drawer(Some(tab), window, cx);
            return;
        }
        self.drawer_close = None;
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::Settings(tab);
        cx.notify();
    }

    pub(crate) fn set_settings_tab(
        &mut self,
        tab: SettingsTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::Settings(tab);
        cx.notify();
    }

    pub(crate) fn swipe_settings(
        &mut self,
        event: &gpui::ScrollEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.source != gpui::ScrollSource::Touch
            || !matches!(self.overlay, Overlay::Settings(_))
        {
            return;
        }
        let delta = event.delta.pixel_delta(gpui::px(1.));
        let distance = match event.touch_phase {
            gpui::TouchPhase::Started => (delta.y.abs() >= delta.x.abs()).then_some(delta.y),
            gpui::TouchPhase::Moved | gpui::TouchPhase::Ended => {
                self.settings_swipe.map(|distance| distance + delta.y)
            }
            gpui::TouchPhase::Cancelled => None,
        };
        self.settings_swipe = match event.touch_phase {
            gpui::TouchPhase::Ended => None,
            _ => distance,
        };
        if let Some(distance) = distance {
            if distance >= gpui::px(56.) {
                self.close_overlays(window, cx);
            }
            cx.stop_propagation();
        }
    }

    pub(crate) fn settings_forget_target(&self) -> Option<(usize, &ConfirmedPeer)> {
        if self.overlay != Overlay::Settings(SettingsTab::Connection) {
            return None;
        }
        self.pairing
            .confirmed_peer()
            .map(|peer| (self.settings_open_id, peer))
    }

    pub(crate) fn open_qr_scanner(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.pairing_error = None;
        #[cfg(target_os = "android")]
        if self.scan_task.is_none() {
            self.scan_task = Some(cx.spawn_in(window, async move |weak, cx| {
                let result = crate::platform::android::scan_pairing_qr().await;
                let _ = weak.update_in(cx, |screen, window, cx| {
                    screen.scan_task = None;
                    match result {
                        Ok(Some(uri)) => screen.apply_pairing_uri(&uri, window, cx),
                        Ok(None) => {}
                        Err(error) => screen.pairing_error = Some(error),
                    }
                    cx.notify();
                });
            }));
        }
        #[cfg(not(target_os = "android"))]
        {
            self.pairing_error = Some("Paste the pairing URL from the other device.".to_owned());
        }
        cx.notify();
    }

    pub(crate) fn apply_pairing_uri(
        &mut self,
        raw: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            self.pairing,
            PairingStatus::Connecting | PairingStatus::PendingApproval { .. }
        ) || self.machine_busy()
        {
            return;
        }
        let invite = match Invite::from_uri(raw.trim()) {
            Ok(invite) => invite,
            Err(error) => {
                self.pairing_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let Some(path) = self.pairing_key_path() else {
            self.pairing_error =
                Some("Farcaster could not open private storage for the device key.".to_owned());
            cx.notify();
            return;
        };
        self.pairing_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.dismiss_keyboard(window, cx);
        self.drawer_close = None;
        self.settings_swipe = None;
        self.settings_open_id += 1;
        self.overlay = Overlay::Settings(SettingsTab::Connection);
        let previous = self.pairing.confirmed_peer().map(|p| p.peer_id.clone());
        self.park_machine(cx);
        self.pairing = PairingStatus::Connecting;
        self.save();
        self.pairing_error = None;
        let host = invite.address().to_string();
        self.pairing_task = Some(cx.spawn_in(window, async move |weak, cx| {
            let result = async {
                let (endpoint, pending) = farcaster_pairing::run(async move {
                    let key = farcaster_pairing::load_or_create_identity(&path)?;
                    let endpoint = PairingEndpoint::bind_outbound(key).await?;
                    let pending = endpoint.begin_pairing(&invite).await?;
                    Ok((endpoint, pending))
                })
                .await?;
                let verification_code = pending.code().to_owned();
                if weak
                    .update(cx, |screen, cx| {
                        screen.pairing = PairingStatus::PendingApproval {
                            host,
                            verification_code,
                        };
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
            let _ = weak.update_in(cx, |screen, window, cx| {
                match result {
                    Ok(Some(peer)) => {
                        let confirmed = ConfirmedPeer::from_peer(&peer);
                        let key = confirmed.peer_id.clone();
                        if let Some(saved) = screen
                            .machines
                            .iter_mut()
                            .find(|m| m.saved.peer.peer_id == key)
                        {
                            saved.saved.peer.add_address(*peer.address().ip());
                        } else {
                            screen.machines.push(machines::Machine::new(confirmed));
                        }
                        screen.switch_machine(&key, window, cx);
                    }
                    Ok(None) => return,
                    Err(error) => {
                        screen.pairing = PairingStatus::Unpaired;
                        if let Some(key) = previous.as_ref() {
                            screen.switch_machine(key, window, cx);
                        }
                        screen.pairing_error = Some(pairing_error_message(error));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(crate) fn submit_manual_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = self.pairing_input.read(cx).value().to_string();
        self.apply_pairing_uri(&value, window, cx);
    }

    pub(crate) fn cancel_pairing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.pairing,
            PairingStatus::Connecting | PairingStatus::PendingApproval { .. }
        ) {
            self.disconnect_paired(window, cx);
        }
    }

    pub(crate) fn disconnect_paired(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.machine_busy() {
            return;
        }
        self.pairing_task = None;
        self.capture_draft(cx);
        self.clear_remote();
        self.pairing = PairingStatus::Unpaired;
        self.drafts = drafts::open(None, None, None, &mut None);
        self.clear_composer(window, cx);
        self.pairing_error = None;
        if let Some(key) = self.machines.first().map(|m| m.saved.peer.peer_id.clone()) {
            self.switch_machine(&key, window, cx);
        }
        self.save();
        self.pairing_input.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        cx.notify();
    }

    pub(crate) fn select_theme(&mut self, theme: &'static MobileTheme, cx: &mut Context<Self>) {
        self.theme = theme;
        theme.install(cx);
        self.rows.remeasure_items(0..self.rows.item_count());
        self.save();
        cx.notify();
    }

    pub(crate) fn toggle_disclosure(&mut self, disclosure: Disclosure, cx: &mut Context<Self>) {
        if !self.expanded.remove(&disclosure) {
            self.rows.pause_following_tail();
            self.expanded.insert(disclosure);
        }
        if let Some(row) = self.transcript_rows.row_for(disclosure.index()) {
            self.rows.remeasure_items(row..row + 1);
        }
        cx.notify();
    }

    pub(crate) fn clear_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        if self.composer_focused {
            crate::platform::android::reset_composer_ime();
        }
        self.draft_attachment = None;
        self.save_draft_attachment();
        self.composer.update(cx, |input, cx| {
            input.set_value("", window, cx);
        });
        self.capture_draft(cx);
        self.save();
        cx.notify();
    }

    fn composer_snapshot(&self, cx: &App) -> ComposerSnapshot {
        let input = self.composer.read(cx);
        ComposerSnapshot::new(
            input.value().to_string(),
            input.cursor(),
            input.selected_range(),
        )
    }

    fn capture_draft(&mut self, cx: &App) {
        let snapshot = self.composer_snapshot(cx);
        self.drafts.capture_current(snapshot);
    }

    fn save_draft_attachment(&mut self) {
        let upload = self
            .draft_attachment
            .as_ref()
            .map(|attachment| attachment.upload.clone());
        self.drafts.set_upload(upload);
    }

    fn jump_to_latest(&mut self, cx: &mut Context<Self>) {
        self.rows.scroll_to_end();
        cx.notify();
    }

    fn pairing_key_path(&self) -> Option<PathBuf> {
        self.checkpoint_path
            .as_ref()
            .map(|path| path.with_file_name("pairing.key"))
    }

    fn save(&self) {
        let Some(writer) = &self.checkpoint_writer else {
            return;
        };
        let checkpoint = Checkpoint {
            project_preferences: self.project_preferences.clone(),
            draft: String::new(),
            draft_attachment: None,
            legacy_draft: self.legacy_draft.clone(),
            theme: self.theme.name.clone(),
            group_sessions_by_project: self.group_sessions_by_project,
            desktop_draft: self.remote.desktop_draft(),
            remote_session_id: self
                .remote
                .selected
                .as_ref()
                .map(|session| session.id)
                .or(self.remote.restore_id)
                .map(checkpoint::SavedSession::Qualified),
            authenticated_peer: self.pairing.confirmed_peer().cloned(),
            device_name: self.device_name.clone(),
            machines: self.machines.iter().map(|m| m.saved.clone()).collect(),
            pending_prompts: self.remote.saved_prompts(),
        };
        writer.save(checkpoint);
    }
}

fn pairing_error_message(error: PairingError) -> String {
    match error {
        PairingError::Connection | PairingError::Timeout => {
            "Could not complete pairing. Check that both devices are on the same network and get a fresh QR code.".to_owned()
        }
        other => other.to_string(),
    }
}
