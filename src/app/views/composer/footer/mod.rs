mod runtime;
mod usage;

#[cfg(test)]
#[path = "footer_tests.rs"]
mod tests;

use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use super::super::usage::{ComposerUsage, composer_usage};
use super::ComposerAction;
use crate::{
    app::FarcasterApp,
    app::composer::submissions::ComposerSubmit,
    app::ui::assets::AppIcon,
    app::ui::primitives::{AppIconSize, ButtonTone, icon_button_with_size},
    app::ui::theme::{MONO_FONT_FAMILY, theme},
    runtime::RuntimeSignal,
};

impl FarcasterApp {
    pub(in crate::app::views) fn render_composer_controls(
        &self,
        entity: WeakEntity<Self>,
        scroll: &gpui::ScrollHandle,
    ) -> AnyElement {
        let settings = div()
            .id("composer-settings")
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .overflow_x_scroll()
            .track_scroll(scroll)
            .child(div().min_w_0().flex_1())
            .when_some(
                self.editable_draft_project()
                    .zip(self.project.launch.as_ref())
                    .filter(|(_, (location, dirs))| {
                        location.supports_worktrees
                            || !location.is_default
                            || dirs.iter().any(|dir| *dir != location.default_path)
                    }),
                |footer, (path, (location, dirs))| {
                    footer.child(super::start::directory_selector(
                        &path,
                        location,
                        dirs,
                        entity.clone(),
                    ))
                },
            )
            .when_some(self.editable_draft_harness(), |footer, harness| {
                footer.child(super::start::harness_selector(
                    harness,
                    self.active_profile_id(),
                    self.settings.harness_profiles.list().unwrap_or_default(),
                    entity.clone(),
                ))
            })
            .child(usage::UsageControl {
                usage: composer_usage(self),
                compacting: self.snapshot.conversation.compacting,
            })
            .child(runtime::render(self, entity.clone()));

        div()
            .id("composer-footer-controls")
            .min_w_0()
            .flex_1()
            .flex()
            .items_center()
            .gap(theme().space.sm)
            .child(super::attachments::attach_button(entity))
            .child(settings)
            .into_any_element()
    }

    pub(in crate::app::views) fn render_composer_status(
        &self,
        scroll: &gpui::ScrollHandle,
        mode: Option<&str>,
    ) -> AnyElement {
        let Some(mode) = mode else {
            return div().into_any_element();
        };
        let status = div()
            .id("composer-status")
            .debug_selector(|| "composer-status".into())
            .w_full()
            .min_w_0()
            .h(theme().type_scale.line_body)
            .flex_none()
            .flex()
            .items_center()
            .px(theme().space.md)
            .text_size(theme().type_scale.caption)
            .line_height(theme().type_scale.line_body)
            .text_color(theme().colors.muted)
            .overflow_x_scroll()
            .track_scroll(scroll)
            .child(
                div()
                    .flex_none()
                    .pr(theme().space.sm)
                    .font_family(MONO_FONT_FAMILY)
                    .text_size(theme().type_scale.caption)
                    .text_color(theme().colors.indicator)
                    .whitespace_nowrap()
                    .child(mode.to_owned()),
            );
        status.into_any_element()
    }

    pub(super) fn render_composer_actions(
        &self,
        entity: WeakEntity<Self>,
        primary_action: Option<ComposerAction>,
        text_empty: bool,
    ) -> AnyElement {
        use crate::app::workspace::voice::VoiceCapture;
        let t = theme();
        let voice = self.workspace.voice.composer_voice();
        let running = matches!(
            primary_action,
            Some(ComposerAction::Stop | ComposerAction::Steer)
        );
        let send = primary_action.filter(|action| *action != ComposerAction::Stop);
        let button =
            |id: &'static str,
             icon,
             label: &'static str,
             press: fn(&mut Self, &mut gpui::Window, &mut gpui::Context<Self>)| {
                let entity = entity.clone();
                icon_button_with_size(
                    id,
                    icon,
                    label,
                    AppIconSize::Control,
                    ButtonTone::Quiet,
                    move |window, cx| {
                        let _ = entity.update(cx, |this, cx| press(this, window, cx));
                    },
                )
                .debug_selector(move || id.into())
                .rounded_full()
                .bg(t.colors.highlight)
                .text_color(t.colors.text)
            };
        let mic = || {
            let label = if self.voice_enabled() {
                "Record voice message"
            } else {
                "Set up voice in Settings"
            };
            button(
                "composer-mic",
                AppIcon::Microphone,
                label,
                Self::start_composer_voice,
            )
        };
        let cancel = |label| {
            button("composer-cancel-voice", AppIcon::X, label, |app, _, cx| {
                app.cancel_voice(cx)
            })
        };
        let (secondary, primary) = match (voice, send) {
            (Some(VoiceCapture::Starting), _) => (None, cancel("Cancel recording")),
            (Some(VoiceCapture::Transcribing), _) => (None, cancel("Cancel transcription")),
            (Some(VoiceCapture::Recording(_)), _) => (
                Some(cancel("Cancel recording")),
                button(
                    "composer-send-voice",
                    AppIcon::ArrowUp,
                    "Send voice message",
                    |app, _, cx| app.send_composer_voice(cx),
                ),
            ),
            (None, Some(action)) => (
                (text_empty && self.voice_enabled()).then(|| mic().bg(gpui::transparent_black())),
                button(
                    "composer-primary-action",
                    AppIcon::ArrowUp,
                    action.label(),
                    |app, window, cx| app.submit_composer(ComposerSubmit::Send, window, cx),
                ),
            ),
            (None, None) if text_empty && self.can_submit() => (None, mic()),
            _ => return div().into_any_element(),
        };
        let stop = running.then(|| {
            button(
                "composer-stop",
                AppIcon::Stop,
                ComposerAction::Stop.label(),
                |app, _, _| app.signal_composer(RuntimeSignal::Abort),
            )
            .text_color(t.colors.error)
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap(t.space.sm)
            .children(secondary)
            .children(stop)
            .child(primary)
            .into_any_element()
    }
}

fn context_value(usage: &ComposerUsage) -> Option<String> {
    let count = match (usage.context_used, usage.context_total) {
        (Some(used), Some(total)) => Some(format!("{used} / {total} tokens")),
        (Some(used), None) => Some(format!("{used} tokens")),
        _ => None,
    };
    match (count, usage.context_percent) {
        (Some(count), Some(percent)) => Some(format!("{count} · {percent:.0}%")),
        (Some(count), None) => Some(count),
        (None, Some(percent)) => Some(format!("{percent:.0}%")),
        (None, None) => None,
    }
}

fn context_meter(percent: Option<f64>) -> AnyElement {
    let theme = theme();
    farcaster_chat_ui::composer::context_meter(
        percent,
        theme.icons.control,
        farcaster_chat_ui::composer::ContextMeterColors {
            track: theme.colors.border,
            normal: theme.colors.text,
            warning: theme.colors.warning,
            error: theme.colors.error,
        },
    )
}
