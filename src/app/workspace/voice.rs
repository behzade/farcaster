use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use gpui::{Context, Entity, Window};

use super::{neovim::CodeContext, send_to_chat::CodeDestination};
use crate::app::{AppSurface, FarcasterApp, composer::attachments::AttachmentSelection};

#[path = "voice_hex.rs"]
mod hex;
pub(in crate::app) use hex::{check_hex_streams, transcribe_pcm};
#[path = "voice_meter.rs"]
mod meter;
use meter::Recording;
#[path = "voice_shortcut.rs"]
mod shortcut;
#[path = "voice_speech.rs"]
mod speech;

const MIN_RECORDING: Duration = Duration::from_millis(300);
const DOUBLE_TAP: Duration = Duration::from_millis(350);

#[derive(Default)]
enum Gesture {
    #[default]
    Idle,
    Tapped(Instant),
    Pressed {
        second_tap: bool,
    },
    Holding,
    Locked,
    Used,
}

pub(in crate::app) enum VoiceCapture {
    Starting,
    Recording(Entity<Recording>),
    Transcribing,
}

#[derive(Default)]
pub(in crate::app) struct VoiceState {
    pub(in crate::app) available: bool,
    pub(in crate::app) settings_error: Option<String>,
    availability_check: Option<gpui::Task<()>>,
    key_down: Option<String>,
    modifier_shortcut: shortcut::ModifierShortcut,
    pub(in crate::app) capturing_shortcut: bool,
    gesture: Gesture,
    press: u64,
    input: Option<Input>,
    pending: HashMap<String, String>,
    replies: HashSet<PathBuf>,
    speech: Option<speech::Speech>,
    speech_generation: u64,
}

struct Input {
    id: String,
    destination: CodeDestination,
    attachments: AttachmentSelection,
    project: PathBuf,
    context: Option<CodeContext>,
    capturing_context: bool,
    transcript: Option<String>,
    recorder: hex::Dictation,
    capture: VoiceCapture,
    in_composer: bool,
}

impl VoiceState {
    pub(in crate::app) fn release_keys(&mut self, modifiers: gpui::Modifiers) {
        self.key_down = None;
        self.capturing_shortcut = false;
        self.modifier_shortcut.reset(modifiers);
    }

    pub(in crate::app) fn recording(&self) -> Option<&Entity<Recording>> {
        match &self.input.as_ref()?.capture {
            VoiceCapture::Recording(meter) => Some(meter),
            _ => None,
        }
    }

    pub(in crate::app) fn composer_voice(&self) -> Option<&VoiceCapture> {
        let input = self.input.as_ref()?;
        input.in_composer.then_some(&input.capture)
    }

    pub(in crate::app) fn leave_composer(&mut self) {
        let Some(input) = self.input.as_mut().filter(|input| input.in_composer) else {
            return;
        };
        // A sent recording can finish in its original chat. Stop an open mic.
        if matches!(input.capture, VoiceCapture::Transcribing) {
            input.in_composer = false;
        } else {
            self.input.take();
        }
    }

    pub(in crate::app) fn submission_result(
        &mut self,
        id: Option<&str>,
        accepted: bool,
        session: Option<&Path>,
    ) {
        if id.and_then(|id| self.pending.remove(id)).is_some()
            && accepted
            && let Some(session) = session
        {
            self.replies.insert(session.to_path_buf());
        }
    }

    pub(in crate::app) fn stopped(&mut self, target: &str, session: Option<&Path>) {
        self.pending.retain(|_, destination| destination != target);
        if let Some(session) = session {
            self.replies.remove(session);
        }
    }
}

impl FarcasterApp {
    pub(in crate::app) fn refresh_voice_availability(&mut self, cx: &mut Context<Self>) {
        self.workspace.voice.availability_check = Some(cx.spawn(async move |weak, cx| {
            let available = cx
                .background_executor()
                .spawn(async { hex::available() })
                .await;
            let _ = weak.update(cx, |this, cx| {
                this.workspace.voice.available = available;
                this.notify_composer(cx);
                cx.notify();
            });
        }));
    }

    pub(in crate::app) fn voice_enabled(&self) -> bool {
        self.settings.voice_enabled && self.workspace.voice.available
    }

    pub(in crate::app) fn toggle_settings_voice(&mut self, cx: &mut Context<Self>) {
        if !self.workspace.voice.available {
            return;
        }
        let enabled = !self.settings.voice_enabled;
        match crate::app::persistence::open().and_then(|store| store.save_voice_enabled(enabled)) {
            Ok(()) => {
                self.settings.voice_enabled = enabled;
                self.workspace.voice.settings_error = None;
                if !enabled {
                    self.cancel_voice(cx);
                    self.workspace.voice.pending.clear();
                    self.workspace.voice.replies.clear();
                }
            }
            Err(error) => self.workspace.voice.settings_error = Some(error),
        }
        self.notify_composer(cx);
        cx.notify();
    }

    pub(in crate::app) fn start_composer_voice(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.surface != AppSurface::Chat
            || !self.can_submit()
            || self.workspace.voice.input.is_some()
            || !self.composer.input.read(cx).value().trim().is_empty()
        {
            return;
        }
        if !self.voice_enabled() {
            self.settings.tab = super::SettingsTab::General;
            self.open_settings(window, cx);
            return;
        }
        self.start_voice(window, cx);
        if let Some(input) = &mut self.workspace.voice.input {
            input.in_composer = true;
            self.workspace.voice.gesture = Gesture::Idle;
            self.notify_composer(cx);
        }
    }

    pub(in crate::app) fn send_composer_voice(&mut self, cx: &mut Context<Self>) {
        if matches!(
            self.workspace.voice.composer_voice(),
            Some(VoiceCapture::Recording(_))
        ) {
            self.finish_voice(cx);
        }
    }

    pub(in crate::app) fn voice_key_down(
        &mut self,
        stroke: &gpui::Keystroke,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if matches!(
            stroke.key.as_str(),
            "shift"
                | "control"
                | "ctrl"
                | "alt"
                | "option"
                | "cmd"
                | "super"
                | "platform"
                | "fn"
                | "function"
        ) {
            return false;
        }
        self.workspace.voice.modifier_shortcut.key_down(&stroke.key);
        if stroke.key == "escape" {
            if self.workspace.voice.composer_voice().is_some() {
                self.cancel_voice(cx);
                return true;
            }
            if self.workspace.voice.capturing_shortcut {
                self.workspace.voice.capturing_shortcut = false;
                self.workspace.voice.settings_error = None;
                self.workspace.voice.key_down = Some(stroke.key.clone());
                cx.notify();
                return true;
            }
            if shortcut::modifier_binding(self.voice_shortcut()).is_some() {
                self.interrupt_voice_gesture(cx);
            }
            return false;
        }
        if self.workspace.voice.key_down.as_deref() == Some(&stroke.key) {
            return true;
        }
        if self.capture_voice_shortcut(stroke, cx) {
            self.workspace.voice.key_down = Some(stroke.key.clone());
            return true;
        }
        if !self.matches_voice_shortcut(stroke, cx) {
            self.interrupt_voice_gesture(cx);
            return false;
        }
        self.press_voice_shortcut(&stroke.key, window, cx)
    }

    fn press_voice_shortcut(
        &mut self,
        key: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_start_voice(window, cx) || self.workspace.voice.composer_voice().is_some() {
            return false;
        }
        self.workspace.voice.key_down = Some(key.into());
        if matches!(self.workspace.voice.gesture, Gesture::Locked) {
            self.workspace.voice.gesture = Gesture::Used;
            self.finish_voice(cx);
            return true;
        }
        let second_tap = matches!(self.workspace.voice.gesture, Gesture::Tapped(at) if at.elapsed() <= DOUBLE_TAP);
        self.workspace.voice.gesture = Gesture::Pressed { second_tap };
        self.start_voice(window, cx);
        self.workspace.voice.press = self.workspace.voice.press.wrapping_add(1);
        let press = self.workspace.voice.press;
        cx.spawn_in(window, async move |weak, cx| {
            cx.background_executor().timer(MIN_RECORDING).await;
            let _ = weak.update_in(cx, |this, window, cx| {
                if this.workspace.voice.press == press
                    && matches!(this.workspace.voice.gesture, Gesture::Pressed { .. })
                    && this.voice_window_ready(window, cx)
                {
                    this.workspace.voice.gesture = Gesture::Holding;
                    cx.notify();
                }
            });
        })
        .detach();
        true
    }

    pub(in crate::app) fn interrupt_voice_gesture(&mut self, cx: &mut Context<Self>) {
        match self.workspace.voice.gesture {
            Gesture::Pressed { .. } | Gesture::Holding | Gesture::Locked => {
                self.workspace.voice.input.take();
                self.workspace.voice.gesture = Gesture::Used;
                cx.notify();
            }
            Gesture::Tapped(_) => self.workspace.voice.gesture = Gesture::Used,
            _ => {}
        }
    }

    pub(in crate::app) fn voice_key_up(
        &mut self,
        event: &gpui::KeyUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.workspace
            .voice
            .modifier_shortcut
            .key_up(&event.keystroke.key);
        if self.workspace.voice.key_down.as_deref() != Some(&event.keystroke.key) {
            return;
        }
        window.prevent_default();
        cx.stop_propagation();
        self.release_voice_shortcut(cx);
    }

    fn release_voice_shortcut(&mut self, cx: &mut Context<Self>) {
        self.workspace.voice.key_down = None;
        match std::mem::take(&mut self.workspace.voice.gesture) {
            Gesture::Pressed { second_tap: true } => {
                self.workspace.voice.gesture = Gesture::Locked;
                cx.notify();
            }
            Gesture::Pressed { second_tap: false } => {
                self.workspace.voice.input.take();
                self.workspace.voice.gesture = Gesture::Tapped(Instant::now());
                cx.notify();
            }
            Gesture::Holding => self.finish_voice(cx),
            Gesture::Locked => self.workspace.voice.gesture = Gesture::Locked,
            _ => {}
        }
    }

    fn finish_voice(&mut self, cx: &mut Context<Self>) {
        if let Some(input) = &mut self.workspace.voice.input
            && let VoiceCapture::Recording(meter) = &input.capture
            && meter.read(cx).started.elapsed() >= MIN_RECORDING
        {
            input.capture = VoiceCapture::Transcribing;
            input.recorder.finish();
        } else {
            self.workspace.voice.input.take();
        }
        self.notify_composer(cx);
        cx.notify();
    }

    pub(in crate::app) fn cancel_voice(&mut self, cx: &mut Context<Self>) {
        self.workspace.voice.gesture = Gesture::Used;
        self.workspace.voice.input.take();
        self.workspace.voice.speech.take();
        self.notify_composer(cx);
        cx.notify();
    }

    fn voice_window_ready(&self, window: &Window, cx: &gpui::App) -> bool {
        window.is_window_active()
            && !self.native_workspace_covered_by_overlay()
            && self.keyboard_overlay_focus(window, cx).is_none()
    }

    fn can_start_voice(&self, window: &Window, cx: &gpui::App) -> bool {
        self.voice_enabled()
            && matches!(
                self.workspace.surface,
                AppSurface::Chat | AppSurface::Editor
            )
            && self.voice_window_ready(window, cx)
    }

    fn start_voice(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace.voice.speech.take();
        self.workspace.voice.input.take();
        if !self.can_start_voice(window, cx) {
            return;
        }
        let editor = if self.workspace.surface == AppSurface::Editor {
            let Some(editor) = self
                .workspace
                .editor
                .view
                .clone()
                .filter(|_| self.workspace.editor.ready)
            else {
                return;
            };
            Some(editor)
        } else {
            None
        };
        let project = self.workspace_project();
        let Some(destination) = self.current_code_destination() else {
            return;
        };
        if destination
            .harness
            .is_some_and(|harness| !self.ensure_backend_trust(harness, &project, window, cx))
        {
            return;
        }
        let (recorder, events) = match hex::Dictation::start() {
            Ok(recording) => recording,
            Err(error) => {
                self.notify_workspace_error("Voice", error, cx);
                return;
            }
        };
        let id = uuid::Uuid::new_v4().to_string();
        let capture = editor.map(|editor| editor.update(cx, |editor, cx| editor.capture_code(cx)));
        self.workspace.voice.input = Some(Input {
            id: id.clone(),
            destination,
            attachments: if capture.is_none() {
                AttachmentSelection::current(self)
            } else {
                AttachmentSelection::default()
            },
            project,
            context: None,
            capturing_context: capture.is_some(),
            transcript: None,
            recorder,
            capture: VoiceCapture::Starting,
            in_composer: false,
        });
        if let Some(capture) = capture {
            let capture_id = id.clone();
            cx.spawn_in(window, async move |weak, cx| {
                let result = capture.await;
                let _ = weak.update_in(cx, |this, window, cx| {
                    let Some(input) = this
                        .workspace
                        .voice
                        .input
                        .as_mut()
                        .filter(|input| input.id == capture_id)
                    else {
                        return;
                    };
                    match result {
                        Ok(context) => {
                            input.context = Some(context);
                            input.capturing_context = false;
                        }
                        Err(error) => {
                            this.voice_failed(error, cx);
                            return;
                        }
                    }
                    this.submit_voice_if_ready(window, cx);
                });
            })
            .detach();
        }
        cx.spawn_in(window, async move |weak, cx| {
            while let Ok(event) = events.recv().await {
                let keep = weak
                    .update_in(cx, |this, window, cx| {
                        let Some(input) = this
                            .workspace
                            .voice
                            .input
                            .as_mut()
                            .filter(|input| input.id == id)
                        else {
                            return false;
                        };
                        match event {
                            hex::Event::Recording(levels) => {
                                input.capture = VoiceCapture::Recording(Recording::new(
                                    Instant::now(),
                                    levels.subscribe(),
                                    cx,
                                ));
                                this.notify_composer(cx);
                            }
                            hex::Event::Transcript(text) => input.transcript = Some(text),
                            hex::Event::Failed(error) => {
                                this.voice_failed(error, cx);
                                return false;
                            }
                        }
                        this.submit_voice_if_ready(window, cx);
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn voice_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.workspace.voice.gesture = Gesture::Used;
        self.workspace.voice.input.take();
        self.notify_composer(cx);
        self.notify_workspace_error("Voice", error, cx);
    }

    fn submit_voice_if_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self
            .workspace
            .voice
            .input
            .take_if(|input| !input.capturing_context && input.transcript.is_some())
        else {
            return;
        };
        self.notify_composer(cx);
        let Some(transcript) = input.transcript.filter(|text| !text.trim().is_empty()) else {
            cx.notify();
            return;
        };
        let target = input.destination.target.clone();
        let message = match input.context {
            Some(context) => context.prompt(&transcript),
            None => transcript.trim().to_owned(),
        };
        if let Some(id) = self.submit_to_chat(
            input.destination,
            input.project,
            message,
            input.attachments,
            window,
            cx,
        ) {
            self.dismiss_code_task_notice(cx);
            self.workspace.voice.pending.insert(id, target);
        }
        cx.notify();
    }

    pub(in crate::app) fn speak_voice_reply(
        &mut self,
        body: &str,
        target: Option<&(PathBuf, PathBuf)>,
        cx: &mut Context<Self>,
    ) {
        let Some((session, _)) = target else {
            return;
        };
        if !self.workspace.voice.replies.remove(session) {
            return;
        }
        if self.workspace.surface == AppSurface::Chat || self.workspace.voice.input.is_some() {
            cx.notify();
            return;
        }
        let Some(text) = speech::spoken_opening(body) else {
            cx.notify();
            return;
        };
        self.workspace.voice.speech.take();
        let (player, done) = match speech::Speech::start(text) {
            Ok(player) => player,
            Err(error) => {
                self.notify_workspace_error("Voice", error, cx);
                return;
            }
        };
        self.workspace.voice.speech = Some(player);
        self.workspace.voice.speech_generation =
            self.workspace.voice.speech_generation.wrapping_add(1);
        let generation = self.workspace.voice.speech_generation;
        cx.spawn(async move |weak, cx| {
            let result = done.recv().await;
            let _ = weak.update(cx, |this, cx| {
                if this.workspace.voice.speech_generation != generation {
                    return;
                }
                this.workspace.voice.speech.take();
                if let Ok(Err(error)) = result {
                    this.notify_workspace_error("Voice", error, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
#[path = "voice_tests.rs"]
mod tests;
