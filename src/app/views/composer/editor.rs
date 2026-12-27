use gpui::{
    App, Entity, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton,
    ParentElement as _, RenderOnce, Styled as _, WeakEntity, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::ElementExt as _;
use gpui_component::input::{
    Editor, EditorState, MoveDown, MoveUp, Paste, TextDecoration, TextDecorationCollection,
};

use super::super::FarcasterApp;
use crate::app::ui::theme::{UI_FONT_FAMILY, theme, ui_font};
use crate::app::workspace::voice::VoiceCapture;
use crate::app::{
    COMPOSER_KEY_CONTEXT, ComposerCompletionAccept, ComposerCompletionDismiss,
    ComposerCompletionNext, ComposerCompletionPrevious, ComposerHistoryNext,
    ComposerHistoryPrevious,
};

#[derive(IntoElement)]
pub(super) struct ComposerInput {
    composer: Entity<EditorState>,
    app: WeakEntity<FarcasterApp>,
    suggestion_count: usize,
    popup: Option<super::suggestions::CompletionMenu>,
}

impl ComposerInput {
    pub(super) fn new(
        composer: Entity<EditorState>,
        app: WeakEntity<FarcasterApp>,
        suggestion_count: usize,
        popup: Option<super::suggestions::CompletionMenu>,
    ) -> Self {
        Self {
            composer,
            app,
            suggestion_count,
            popup,
        }
    }
}

impl RenderOnce for ComposerInput {
    fn render(self, window: &mut gpui::Window, cx: &mut App) -> impl IntoElement {
        crate::app::ui::accessibility::observe_accessible_input(&self.composer, window, cx);
        let highlights = self.app.upgrade().map(|app| {
            let app = app.read(cx);
            (
                app.composer.decorations.clone(),
                crate::app::composer::highlighting::decorations(
                    &self.composer.read(cx).value(),
                    &app.snapshot.commands,
                    &app.composer.project_files,
                ),
            )
        });
        let presentation = window.use_keyed_state(
            gpui::ElementId::NamedInteger(
                "composer-presentation".into(),
                self.composer.entity_id().as_u64(),
            ),
            cx,
            |_, _| ComposerPresentation::default(),
        );
        let value = self.composer.read(cx).value();
        if let Some((collection, decorations)) = highlights {
            presentation.update(cx, |state, cx| {
                state.update_highlights(&collection, &value, decorations, cx)
            });
        }
        let height = composer_height(&value, presentation.read(cx).width, window);
        let current_view = window.current_view();
        let measured = presentation.clone();
        let previous_history_entity = self.app.clone();
        let next_history_entity = self.app.clone();
        let previous_completion_entity = self.app.clone();
        let next_completion_entity = self.app.clone();
        let accept_entity = self.app.clone();
        let dismiss_entity = self.app.clone();
        let paste_entity = self.app.clone();
        let key_entity = self.app.clone();
        let cursor_entity = self.app.clone();
        let composer_for_paste = self.composer.clone();
        let suggestion_count = self.suggestion_count;
        let mut key_context = gpui::KeyContext::default();
        key_context.add(COMPOSER_KEY_CONTEXT);
        if self.popup.is_some() {
            key_context.add("CompletionPopup");
        }
        if suggestion_count > 0 {
            key_context.add("Completions");
        }

        div()
            .id("composer-input")
            .key_context(key_context)
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .font_family(UI_FONT_FAMILY)
            .text_size(composer_font_size())
            .line_height(composer_line_height())
            .ml(-px(6.))
            .pl(
                (theme().space.sm - gpui_component::Size::default().input_px().min(px(6.)))
                    .max(px(0.)),
            )
            .pr(theme().space.sm)
            .capture_action(move |_: &Paste, _, cx| {
                if paste_entity
                    .update(cx, |this, cx| {
                        this.paste_composer_image(cx) || this.paste_composer_text(cx)
                    })
                    .unwrap_or(false)
                {
                    cx.stop_propagation();
                    return;
                }

                let composer = composer_for_paste.clone();
                cx.defer(move |cx| {
                    composer.update(cx, |input, cx| {
                        let offset = input.scroll_offset();
                        input.set_scroll_offset(point(offset.x, px(-1.0e9)), cx);
                    });
                });
            })
            .on_action(move |_: &ComposerHistoryPrevious, window, cx| {
                let handled = previous_history_entity
                    .update(cx, |this, cx| {
                        this.select_previous_composer_suggestion(suggestion_count, cx)
                            || this.handle_composer_history_key("up", window, cx)
                    })
                    .unwrap_or(false);
                if !handled {
                    window.dispatch_action(Box::new(MoveUp), cx);
                }
                cx.stop_propagation();
            })
            .on_action(move |_: &ComposerHistoryNext, window, cx| {
                let handled = next_history_entity
                    .update(cx, |this, cx| {
                        this.select_next_composer_suggestion(suggestion_count, cx)
                            || this.handle_composer_history_key("down", window, cx)
                    })
                    .unwrap_or(false);
                if !handled {
                    window.dispatch_action(Box::new(MoveDown), cx);
                }
                cx.stop_propagation();
            })
            .on_action(move |_: &ComposerCompletionPrevious, _, cx| {
                let _ = previous_completion_entity.update(cx, |this, cx| {
                    this.select_previous_composer_suggestion(suggestion_count, cx);
                });
                cx.stop_propagation();
            })
            .on_action(move |_: &ComposerCompletionNext, _, cx| {
                let _ = next_completion_entity.update(cx, |this, cx| {
                    this.select_next_composer_suggestion(suggestion_count, cx);
                });
                cx.stop_propagation();
            })
            .on_action(move |_: &ComposerCompletionAccept, window, cx| {
                let _ = accept_entity.update(cx, |this, cx| {
                    this.accept_composer_completion(window, cx);
                });
                cx.stop_propagation();
            })
            .on_action(move |_: &ComposerCompletionDismiss, _, cx| {
                let _ = dismiss_entity.update(cx, |this, cx| {
                    this.views
                        .composer
                        .update(cx, |view, cx| view.dismiss_completions(cx));
                });
                cx.stop_propagation();
            })
            .capture_key_down(move |_: &KeyDownEvent, _, cx| {
                capture_after_input(key_entity.clone(), cx);
            })
            .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                capture_after_input(cursor_entity.clone(), cx);
            })
            .child(
                composer_editor(&self.composer, height)
                    .relative()
                    .when_some(self.popup, |editor, popup| {
                        editor.child(
                            gpui::deferred(
                                div()
                                    .absolute()
                                    .top(gpui::relative(1.0))
                                    .left(theme().space.sm + px(6.0))
                                    .right(theme().space.sm)
                                    .child(
                                        gpui::anchored()
                                            .snap_to_window_with_margin(theme().space.sm)
                                            .child(popup),
                                    ),
                            )
                            .with_priority(10),
                        )
                    })
                    .on_prepaint(move |bounds, _, cx| {
                        let padding = gpui_component::Size::default().input_px();
                        let width =
                            bounds.size.width - padding - padding.min(px(6.)) - px(6.) - px(10.);
                        if measured.read(cx).width != Some(width) {
                            measured.update(cx, |state, _| state.width = Some(width));
                            cx.notify(current_view);
                        }
                    }),
            )
    }
}

fn capture_after_input(entity: WeakEntity<FarcasterApp>, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = entity.update(cx, |this, cx| this.capture_composer_session(cx));
    });
}

#[derive(Default)]
struct ComposerPresentation {
    width: Option<gpui::Pixels>,
    value: gpui::SharedString,
    decorations: Vec<TextDecoration>,
}

impl ComposerPresentation {
    fn update_highlights(
        &mut self,
        collection: &TextDecorationCollection,
        value: &gpui::SharedString,
        decorations: Vec<TextDecoration>,
        cx: &mut App,
    ) {
        let ranges: Vec<_> = decorations
            .iter()
            .map(|decoration| decoration.range.clone())
            .collect();
        let intact = collection.get_ranges(cx) == ranges;
        if self.value == *value && self.decorations == decorations && intact {
            return;
        }
        collection.set(decorations.clone(), cx);
        self.value = value.clone();
        self.decorations = decorations;
    }
}

fn composer_height(
    value: &gpui::SharedString,
    width: Option<gpui::Pixels>,
    window: &gpui::Window,
) -> gpui::Pixels {
    // Kit's display map uses LineWrapper, whose breaks differ from shape_text.
    let mut wrapper = window
        .text_system()
        .line_wrapper(ui_font(), composer_font_size());
    let width = width.filter(|width| *width > px(0.0));
    let mut rows = 0;
    for line in value.split('\n') {
        rows += 1;
        if let Some(width) = width {
            rows += wrapper
                .wrap_line(
                    &[gpui::LineFragment::text(line)],
                    width,
                    gpui::IndentAdjustment::SameIndent,
                )
                .take(8 - rows)
                .count();
        }
        if rows >= 8 {
            break;
        }
    }
    composer_line_height() * rows.clamp(1, 8)
}

fn composer_font_size() -> gpui::Pixels {
    theme().type_scale.reading
}

fn composer_line_height() -> gpui::Pixels {
    theme().type_scale.line_composer
}

fn editor_height(content: gpui::Pixels) -> gpui::Pixels {
    content + gpui_component::Size::default().input_py() * 2.
}

pub(super) fn voice_strip(
    capture: &VoiceCapture,
    focus: &gpui::FocusHandle,
    app: WeakEntity<FarcasterApp>,
) -> impl IntoElement {
    let t = theme();
    let strip = div()
        .id("composer-voice")
        .track_focus(focus)
        .w_full()
        .h(editor_height(composer_line_height()))
        .px(t.space.sm)
        .flex()
        .items_center()
        .text_size(t.type_scale.body)
        .text_color(t.colors.muted)
        .on_key_down(move |event, window, cx| {
            if event.keystroke.key == "enter" && !event.keystroke.modifiers.modified() {
                window.prevent_default();
                cx.stop_propagation();
                let _ = app.update(cx, |app, cx| app.send_composer_voice(cx));
            }
        });
    match capture {
        VoiceCapture::Starting => strip.child("Starting microphone…"),
        VoiceCapture::Recording(meter) => {
            strip.child(div().w(t.size(152.)).max_w_full().child(meter.clone()))
        }
        VoiceCapture::Transcribing => strip.child("Transcribing…"),
    }
}

fn composer_editor(input: &Entity<EditorState>, height: gpui::Pixels) -> gpui::Stateful<gpui::Div> {
    let newline = input.clone();
    let height = editor_height(height);
    div()
        .id("composer-editor")
        .w_full()
        .h(height)
        .capture_action(move |action: &gpui_component::input::Enter, window, cx| {
            if action.shift {
                use gpui::EntityInputHandler as _;
                newline.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "\n", window, cx);
                    cx.emit(gpui_component::input::InputEvent::PressEnter {
                        secondary: action.secondary,
                        shift: true,
                    });
                });
                cx.stop_propagation();
            }
        })
        .child(
            Editor::new(input)
                .w_full()
                .h(height)
                // GPUI's code editor lays out at least two rows. Keep its extra
                // row out of the toolbar when the composer shows just one.
                .overflow_hidden()
                .font_family(UI_FONT_FAMILY)
                .text_size(composer_font_size())
                .line_height(composer_line_height())
                .appearance(false)
                .p_0(),
        )
}

#[cfg(test)]
#[path = "editor_tests.rs"]
mod tests;
