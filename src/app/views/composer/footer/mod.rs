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

    pub(in crate::app::views) fn render_composer_actions(
        &self,
        entity: WeakEntity<Self>,
        primary_action: Option<ComposerAction>,
    ) -> AnyElement {
        div()
            .flex_none()
            .w(theme().controls.icon_button)
            .flex()
            .items_center()
            .justify_end()
            .when_some(primary_action, |slot, action| {
                let icon = match action {
                    ComposerAction::Stop => AppIcon::Stop,
                    _ => AppIcon::ArrowUp,
                };
                slot.child(
                    icon_button_with_size(
                        "composer-primary-action",
                        icon,
                        action.label(),
                        AppIconSize::Control,
                        ButtonTone::Quiet,
                        move |window, cx| {
                            let _ = entity.update(cx, |this, cx| {
                                if action == ComposerAction::Stop {
                                    this.signal_composer(RuntimeSignal::Abort);
                                } else {
                                    let value =
                                        this.composer.input.read(cx).value().trim().to_owned();
                                    if !value.is_empty() || this.has_composer_attachments() {
                                        this.submit(value, this.enter_mode(), window, cx);
                                    }
                                }
                            });
                        },
                    )
                    .debug_selector(|| "composer-primary-action".into())
                    .rounded_full()
                    .bg(theme().colors.highlight)
                    .text_color(if action == ComposerAction::Stop {
                        theme().colors.error
                    } else {
                        theme().colors.text
                    }),
                )
            })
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
