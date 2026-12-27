mod attachments;
mod dialogs;
mod editor;
mod footer;
mod queue;
mod start;
mod suggestions;
#[cfg(test)]
mod tests;
mod widgets;

use farcaster_sessions::{ComposerAction, composer_primary_action};
use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, MouseButton,
    ParentElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use super::super::FarcasterApp;
use crate::{
    app::composer::{file_mentions, slash_commands, user_invocations},
    app::ui::theme::theme,
    app::workspace::voice::VoiceCapture,
};

#[cfg(test)]
use dialogs::{
    choice_copy, dialog_copy, dialog_number_selection, numbered_dialog_choice, plain_text_html,
};

impl FarcasterApp {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_composer(
        &self,
        entity: WeakEntity<Self>,
        suggestion_selection: usize,
        completions_dismissed: bool,
        suggestion_scroll: &gpui::ScrollHandle,
        footer_scroll: &gpui::ScrollHandle,
        status_scroll: &gpui::ScrollHandle,
        mode: Option<&str>,
        focused: bool,
        cx: &App,
    ) -> AnyElement {
        if self
            .extensions
            .active
            .dialog
            .as_ref()
            .is_some_and(crate::protocol::ExtensionUiRequest::is_blocking)
        {
            if self.modal_rendered_in_native_window() {
                return div().into_any_element();
            }
            return div()
                .w_full()
                .flex_none()
                .flex()
                .flex_col()
                .child(self.render_composer_request(entity, focused))
                .child(self.render_composer_status(status_scroll, mode))
                .into_any_element();
        }

        let composer = self.composer.input.read(cx);
        let composer_text = composer.value().to_string();
        let composer_cursor = composer.cursor().min(composer_text.len());
        let composer_value = composer_text.trim();
        let composer_prefix = &composer_text[..composer_cursor];
        let command_suggestions = slash_commands::suggestions_for_harness(
            composer_prefix.trim_start(),
            &self.snapshot.commands,
            self.active_harness(),
        )
        .into_iter()
        .chain(user_invocations::suggestions(
            composer_prefix,
            &self.snapshot.commands,
        ))
        .take(8)
        .collect::<Vec<_>>();
        let command_suggestion_count = command_suggestions.len();
        let exact_command = slash_commands::is_exact_for_harness(
            composer_value,
            &self.snapshot.commands,
            self.active_harness(),
        );
        let primary_action = composer_primary_action(
            !composer_value.is_empty() || self.has_composer_attachments(),
            self.can_submit(),
            exact_command,
            self.snapshot.conversation.running,
        );
        let mention_query = file_mentions::query_at_cursor(&composer_text, composer_cursor);
        let file_suggestions = mention_query
            .as_ref()
            .map(|query| file_mentions::matches(&self.composer.project_files, &query.text))
            .unwrap_or_default();
        let widgets_above = widgets::render("above", &self.extensions.active.above_widgets);
        let widgets_below = widgets::render("below", &self.extensions.active.below_widgets);
        let mention_selection = suggestion_selection.min(file_suggestions.len().saturating_sub(1));
        let command_selection =
            suggestion_selection.min(command_suggestion_count.saturating_sub(1));
        let suggestion_count = if file_suggestions.is_empty() {
            command_suggestion_count
        } else {
            file_suggestions.len()
        };
        let invocation_query = user_invocations::invocation_query(composer_prefix);
        let slash_query = composer_prefix
            .trim_start()
            .strip_prefix('/')
            .filter(|query| !query.chars().any(char::is_whitespace));
        let completion_open = focused
            && !completions_dismissed
            && (mention_query.is_some() || invocation_query.is_some() || slash_query.is_some());
        let suggestion_count = if completion_open { suggestion_count } else { 0 };
        let popup = completion_open.then(|| {
            let is_file = mention_query.is_some();
            let (title, query, empty) = if let Some(query) = &mention_query {
                (
                    "Files",
                    query.text.clone(),
                    self.composer
                        .project_files_error
                        .clone()
                        .unwrap_or_else(|| "No matching files".into()),
                )
            } else if let Some(query) = invocation_query {
                (
                    "Skills & prompts",
                    query.to_owned(),
                    "No matching skills or prompts".into(),
                )
            } else {
                (
                    "Commands",
                    slash_query.unwrap_or_default().to_owned(),
                    if self.snapshot.commands.is_empty() {
                        "Commands aren't available for this session".into()
                    } else {
                        "No matching commands".into()
                    },
                )
            };
            suggestions::CompletionMenu {
                files: mention_query.map(|query| (query, file_suggestions)),
                commands: command_suggestions,
                query,
                title,
                empty,
                selected: if is_file {
                    mention_selection
                } else {
                    command_selection
                },
                scroll: suggestion_scroll.clone(),
                app: entity.clone(),
            }
        });
        let actions =
            self.render_composer_actions(entity.clone(), primary_action, composer_value.is_empty());
        let voice = self.workspace.voice.composer_voice();
        let input = match voice {
            Some(capture) => editor::voice_strip(capture, &self.composer.focus, entity.clone())
                .into_any_element(),
            None => editor::ComposerInput::new(
                self.composer.input.clone(),
                entity.clone(),
                suggestion_count,
                popup,
            )
            .into_any_element(),
        };

        let composer_focus = self.composer.focus.clone();
        let composer = div()
            .debug_selector(|| "composer-frame".into())
            .relative()
            .w_full()
            .min_h(theme().layout.composer_min)
            .flex_none()
            .flex()
            .flex_col()
            .justify_between()
            .p(theme().space.sm)
            .rounded(crate::app::ui::primitives::surface_radius())
            .border(theme().border)
            .border_color(composer_border_color(focused))
            .bg(theme().colors.composer)
            .when(voice.is_none(), |composer| {
                let entity = entity.clone();
                composer
                    .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                        style.border_color(theme().colors.accent)
                    })
                    .on_drop(move |files: &gpui::ExternalPaths, window, cx| {
                        let _ = entity.update(cx, |app, cx| {
                            app.attach_composer_paths(files.paths().to_vec(), window, cx);
                        });
                    })
            })
            .shadow(crate::app::ui::primitives::control_shadow())
            .when(
                matches!(
                    voice,
                    Some(VoiceCapture::Starting | VoiceCapture::Recording(_))
                ),
                |composer| {
                    let entity = entity.clone();
                    composer.on_mouse_down_out(move |_, _, cx| {
                        let _ = entity.update(cx, |app, cx| app.cancel_voice(cx));
                    })
                },
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if !window.default_prevented() {
                    composer_focus.focus(window, cx);
                    window.prevent_default();
                }
            })
            .child(
                div()
                    .relative()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .pb(theme().space.xs)
                    .when_some(widgets_above, |composer, widgets| composer.child(widgets))
                    .when_some(
                        attachments::render(self, entity.clone()),
                        |composer, attachments| composer.child(attachments),
                    )
                    .child(input)
                    .when_some(widgets_below, |composer, widgets| composer.child(widgets)),
            )
            .child(
                div()
                    .h(theme().controls.icon_button)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(theme().space.sm)
                    .child(self.render_composer_controls(entity.clone(), footer_scroll))
                    .child(actions),
            );

        div()
            .w_full()
            .min_w_0()
            .flex_none()
            .flex()
            .flex_col()
            .when_some(
                self.composer_queue(entity.clone())
                    .and_then(|(queue, on_action)| queue::render(queue, on_action)),
                |composer, queue| composer.child(queue),
            )
            .when(
                self.extensions.active.dialog.is_some() && !self.modal_rendered_in_native_window(),
                |body| body.child(self.render_composer_request(entity.clone(), focused)),
            )
            .child(composer)
            .child(self.render_composer_status(status_scroll, mode))
            .into_any_element()
    }

    fn select_previous_composer_suggestion(
        &mut self,
        suggestion_count: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        self.views.composer.update(cx, |view, cx| {
            view.select_previous_suggestion(suggestion_count, cx)
        })
    }

    fn select_next_composer_suggestion(
        &mut self,
        suggestion_count: usize,
        cx: &mut Context<Self>,
    ) -> bool {
        self.views.composer.update(cx, |view, cx| {
            view.select_next_suggestion(suggestion_count, cx)
        })
    }
}

fn composer_border_color(focused: bool) -> gpui::Rgba {
    if focused {
        let mut color = theme().colors.focus_border;
        color.a *= 0.6;
        color
    } else {
        gpui::rgba(0x00000000)
    }
}
