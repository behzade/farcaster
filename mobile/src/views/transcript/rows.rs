use std::{collections::HashSet, sync::Arc, time::Duration};

use farcaster_chat_ui::activity::command_label;
use farcaster_conversation::activity::activity_header;
use farcaster_conversation::{
    CompactionState, RunStatus, ToolExecutionState, ToolReviewState, TranscriptItem, TranscriptKind,
};
use farcaster_pairing::sessions::ATTACHED_IMAGE_LABEL;
use gpui::component::Disableable as _;
use gpui::component::button::{Button, ButtonVariants as _};
use gpui::component::text::TextView;
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, ClipboardItem, Div, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, RenderOnce, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, Transformation, WeakEntity, Window, div,
    percentage, px,
};

use crate::app::{Disclosure, PendingPrompt, SessionScreen, VoiceAction, VoiceRow};
use crate::rtl::{is_rtl_paragraph, rtl_char_budget, wrap_rtl_lines};
use crate::views::assets::{
    FARSI_FONT_FAMILY, MONO_FONT_FAMILY, MobileIcon, UI_FONT_FAMILY, icon, ui_font,
};
use crate::views::theme::MobileTheme;

#[derive(Default)]
struct CopyCodeState {
    copied: Option<SharedString>,
    reset_task: Option<Task<()>>,
}

#[derive(IntoElement)]
struct CopyCodeButton {
    code: SharedString,
    theme: &'static MobileTheme,
}

impl RenderOnce for CopyCodeButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state("mobile-copy-code", cx, |_, _| CopyCodeState::default());
        let copied = state.read(cx).copied.as_ref() == Some(&self.code);
        let colors = self.theme.colors;
        div()
            .id("copy-code-btn")
            .role(gpui::Role::Button)
            .aria_label(if copied { "Copied code" } else { "Copy code" })
            .size(px(44.))
            .min_h(px(44.))
            .min_w(px(44.))
            .rounded(px(8.))
            .bg(colors.surface.alpha(0.92))
            .border_1()
            .border_color(colors.border.alpha(0.6))
            .flex()
            .items_center()
            .justify_center()
            .text_color(if copied { colors.success } else { colors.muted })
            .active(|btn| btn.bg(colors.highlight).text_color(colors.text))
            .child(icon(
                if copied {
                    MobileIcon::CheckCircle
                } else {
                    MobileIcon::Copy
                },
                px(16.),
            ))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                cx.write_to_clipboard(ClipboardItem::new_string(self.code.to_string()));
                state.update(cx, |state, cx| {
                    state.copied = Some(self.code.clone());
                    state.reset_task = Some(cx.spawn(async move |state, cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        let _ = state.update(cx, |state, cx| {
                            state.copied = None;
                            state.reset_task = None;
                            cx.notify();
                        });
                    }));
                    cx.notify();
                });
            })
    }
}

#[derive(Clone)]
pub(crate) struct TranscriptTarget {
    pub(crate) screen: WeakEntity<SessionScreen>,
    pub(crate) session: farcaster_pairing::sessions::MachineSessionId,
}

impl TranscriptTarget {
    fn update<R>(
        &self,
        cx: &mut App,
        action: impl FnOnce(&mut SessionScreen, &mut gpui::Context<SessionScreen>) -> R,
    ) -> Option<R> {
        self.screen
            .update(cx, |screen, cx| {
                (screen.remote_selected_key() == Some(self.session)).then(|| action(screen, cx))
            })
            .ok()
            .flatten()
    }
}

pub(crate) fn render_transcript_row(
    index: usize,
    items: &[Arc<TranscriptItem>],
    is_last: bool,
    status: Option<RunStatus>,
    expanded: &HashSet<Disclosure>,
    viewport_width: f32,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let row = if items.len() == 1 {
        render_item(index, &items[0], expanded, viewport_width, theme, screen)
    } else {
        render_activity_group(index, items, expanded, viewport_width, theme, screen)
    };
    div()
        .w_full()
        .child(row)
        .when_some(status, |container, status| {
            container.child(render_run_footer(theme, status))
        })
        .when(is_last, |container| container.pb(px(16.)))
        .into_any_element()
}

fn render_item(
    index: usize,
    item: &TranscriptItem,
    expanded: &HashSet<Disclosure>,
    viewport_width: f32,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let open = expanded.contains(&Disclosure::Item(index));
    match item.kind {
        TranscriptKind::User => render_user_row(index, item, viewport_width, theme),
        TranscriptKind::Assistant => render_assistant_row(index, item, viewport_width, theme),
        TranscriptKind::Thinking => render_thinking_row(index, item, open, theme, screen),
        TranscriptKind::Tool => render_tool_row(index, item, open, theme, screen),
        TranscriptKind::Error => render_error_row(index, item, theme),
        TranscriptKind::Notice | TranscriptKind::Custom => render_notice_row(index, item, theme),
        TranscriptKind::Compaction(state) => render_compaction_row(index, state, item, theme),
        TranscriptKind::AgentResult | TranscriptKind::PeerMessage => {
            render_assistant_row(index, item, viewport_width, theme)
        }
    }
}

fn render_activity_group(
    start: usize,
    items: &[Arc<TranscriptItem>],
    expanded: &HashSet<Disclosure>,
    viewport_width: f32,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let style = theme.activity;
    let disclosure = Disclosure::Activity(start);
    let open = expanded.contains(&disclosure);
    let toggle = screen.clone();
    let summary = activity_header(items.iter().map(AsRef::as_ref));
    let label = format!(
        "{} activity details for {summary}",
        if open { "Collapse" } else { "Expand" }
    );
    style
        .group()
        .id(("activity-group", start))
        .child(style.group_heading(
            style.activation_row(("activity-toggle", start), label, move |_, _, cx| {
                cx.stop_propagation();
                let _ = toggle.update(cx, |screen, cx| screen.toggle_disclosure(disclosure, cx));
            }),
            summary,
            open,
            UI_FONT_FAMILY,
        ))
        .when(open, |group| {
            group.child(style.group_detail().children(items.iter().enumerate().map(
                |(offset, item)| {
                    render_item(
                        start + offset,
                        item,
                        expanded,
                        viewport_width,
                        theme,
                        screen.clone(),
                    )
                },
            )))
        })
        .into_any_element()
}

fn render_user_row(
    index: usize,
    item: &TranscriptItem,
    viewport_width: f32,
    theme: &'static MobileTheme,
) -> AnyElement {
    let text = item.complete_text();
    let is_rtl = is_rtl_paragraph(&text);
    let content_width = (viewport_width - 56.0).max(200.0);

    div()
        .w_full()
        .px(px(12.))
        .pt(px(12.))
        .pb(px(4.))
        .child(
            user_bubble(theme)
                .when(!text.is_empty(), |bubble| {
                    bubble.child(render_body_text(
                        ("user-msg", index),
                        &text,
                        is_rtl,
                        content_width,
                        theme,
                    ))
                })
                .when(
                    !item.images.is_empty() || item.label == ATTACHED_IMAGE_LABEL,
                    |bubble| {
                        bubble.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_size(px(13.))
                                .child(icon(MobileIcon::Paperclip, px(14.)))
                                .child(ATTACHED_IMAGE_LABEL),
                        )
                    },
                )
                .children(item.files.iter().map(|file| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(13.))
                        .child(icon(MobileIcon::Paperclip, px(14.)))
                        .child(div().min_w_0().truncate().child(file.name.clone()))
                })),
        )
        .into_any_element()
}

pub(crate) fn render_pending_prompt(
    index: usize,
    prompt: &PendingPrompt,
    swipe_offset: Pixels,
    viewport_width: f32,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let id = prompt.id;
    div()
        .id(SharedString::from(
            farcaster_pairing::sessions::submission_key(id),
        ))
        .w_full()
        .overflow_hidden()
        .when(prompt.error.is_some(), |row| {
            row.on_scroll(move |event, _, cx| {
                if screen
                    .update(cx, |screen, cx| screen.swipe_failed_prompt(id, event, cx))
                    .unwrap_or(false)
                {
                    cx.stop_propagation();
                }
            })
        })
        .child(
            div()
                .relative()
                .left(swipe_offset)
                .child(render_user_row(index, &prompt.item, viewport_width, theme))
                .when_some(prompt.error.as_deref(), |row, error| {
                    row.child(
                        div()
                            .px(px(12.))
                            .text_size(px(12.))
                            .text_color(theme.colors.error)
                            .child(error.to_owned()),
                    )
                }),
        )
        .into_any_element()
}

fn user_bubble(theme: &MobileTheme) -> Div {
    let colors = theme.colors;
    div()
        .w_full()
        .rounded(px(12.))
        .bg(colors.highlight)
        .border_1()
        .border_color(colors.border.alpha(0.35))
        .px(px(14.))
        .py(px(11.))
        .font(ui_font())
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(15.))
        .line_height(px(23.))
        .text_color(colors.text)
}

pub(crate) fn render_voice_row(
    voice: &VoiceRow,
    viewport_width: f32,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
    connected: bool,
    status: Option<RunStatus>,
) -> AnyElement {
    let colors = theme.colors;
    let id = voice.id;
    let key = farcaster_pairing::sessions::submission_key(id);
    let swipe = screen.clone();
    div()
        .id(SharedString::from(key))
        .w_full()
        .overflow_hidden()
        .px(px(12.))
        .pt(px(12.))
        .pb(px(4.))
        .when(voice.dismissible, |row| {
            row.on_scroll(move |event, _, cx| {
                if swipe
                    .update(cx, |screen, cx| screen.swipe_voice(id, event, cx))
                    .unwrap_or(false)
                {
                    cx.stop_propagation();
                }
            })
        })
        .child(
            user_bubble(theme)
                .relative()
                .left(voice.swipe_offset)
                .flex()
                .flex_col()
                .when(
                    voice.text.is_none() || voice.busy || voice.action.is_some(),
                    |body| {
                        body.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when(voice.text.is_none(), |bar| {
                                    bar.child(crate::views::assets::microphone(colors.muted))
                                })
                                .when(voice.busy, |bar| {
                                    bar.child(icon(MobileIcon::SpinnerGap, px(17.)).with_animation(
                                        "voice-progress",
                                        Animation::new(Duration::from_millis(800)).repeat(),
                                        |icon, delta| {
                                            icon.transform(Transformation::rotate(percentage(
                                                delta,
                                            )))
                                        },
                                    ))
                                })
                                .when_some(voice.action, |bar, action| {
                                    let retry = screen.clone();
                                    bar.child(
                                        Button::new("voice-retry")
                                            .ghost()
                                            .min_h(px(44.))
                                            .disabled(!connected)
                                            .label(match action {
                                                VoiceAction::Transcribe => "Retry transcription",
                                                VoiceAction::Send => "Send",
                                            })
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                let _ = retry.update(cx, |screen, cx| {
                                                    screen.retry_voice(id, cx)
                                                });
                                            }),
                                    )
                                }),
                        )
                    },
                )
                .when_some(voice.text.as_deref(), |body, text| {
                    body.child(render_body_text(
                        ("voice-text", 0),
                        text,
                        is_rtl_paragraph(text),
                        (viewport_width - 56.0).max(200.0),
                        theme,
                    ))
                })
                .when_some(voice.delivery_note, |body, note| {
                    body.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child(note),
                    )
                }),
        )
        .when_some(status, |container, status| {
            container.child(render_run_footer(theme, status))
        })
        .into_any_element()
}

fn render_assistant_row(
    index: usize,
    item: &TranscriptItem,
    viewport_width: f32,
    theme: &'static MobileTheme,
) -> AnyElement {
    let colors = theme.colors;
    let text = item.complete_text();
    let is_rtl = is_rtl_paragraph(&text);
    let content_width = (viewport_width - 32.0).max(220.0);

    div()
        .w_full()
        .px(px(16.))
        .pt(px(10.))
        .pb(px(12.))
        .font(ui_font())
        .text_size(px(15.))
        .line_height(px(24.))
        .text_color(colors.text)
        .child(render_body_text(
            ("assistant-msg", index),
            &text,
            is_rtl,
            content_width,
            theme,
        ))
        .into_any_element()
}

fn render_body_text(
    id: (&'static str, usize),
    text: &str,
    is_rtl: bool,
    available_width: f32,
    theme: &'static MobileTheme,
) -> AnyElement {
    if is_rtl && !text.contains("```") {
        let budget = rtl_char_budget(available_width, 15.0);
        let lines = wrap_rtl_lines(text, budget);
        return div()
            .w_full()
            .font_family(FARSI_FONT_FAMILY)
            .flex()
            .flex_col()
            .items_end()
            .gap(px(2.))
            .children(lines.into_iter().map(|line| {
                if line.is_empty() {
                    div().h(px(8.)).into_any_element()
                } else {
                    div()
                        .w_full()
                        .text_right()
                        .whitespace_nowrap()
                        .child(line)
                        .into_any_element()
                }
            }))
            .into_any_element();
    }

    TextView::markdown(id, text.to_owned())
        .style(theme.text_view_style())
        .code_block_actions(move |block, _, _| CopyCodeButton {
            code: block.code(),
            theme,
        })
        .selectable(true)
        .w_full()
        .min_w_0()
        .into_any_element()
}

fn render_thinking_row(
    index: usize,
    item: &TranscriptItem,
    is_expanded: bool,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let colors = theme.colors;
    let full_text = item.complete_text();
    let preview = full_text
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Thinking…")
        .trim()
        .to_owned();
    let has_details = full_text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .count()
        > 1
        || preview.chars().count() > 64;

    div()
        .w_full()
        .px(px(16.))
        .py(px(4.))
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .id(("thinking-toggle", index))
                .w_full()
                .min_h(px(44.))
                .rounded(px(8.))
                .px(px(8.))
                .py(px(6.))
                .flex()
                .items_center()
                .gap(px(8.))
                .active(|row| row.bg(colors.surface))
                .child(div().flex_none().text_color(colors.subtle).child(icon(
                    if is_expanded {
                        MobileIcon::CaretDown
                    } else {
                        MobileIcon::CaretRight
                    },
                    px(14.),
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .italic()
                        .text_size(px(13.))
                        .line_height(px(19.))
                        .text_color(colors.subtle)
                        .child(preview),
                )
                .when(has_details, |row| {
                    row.role(gpui::Role::Button)
                        .aria_expanded(is_expanded)
                        .aria_label(format!(
                            "{} thinking details",
                            if is_expanded { "Collapse" } else { "Expand" }
                        ))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = screen.update(cx, |this, cx| {
                                this.toggle_disclosure(Disclosure::Item(index), cx)
                            });
                        })
                }),
        )
        .when(is_expanded && has_details, |container| {
            container.child(
                div()
                    .ml(px(14.))
                    .pl(px(12.))
                    .py(px(4.))
                    .border_l_2()
                    .border_color(colors.border.alpha(0.65))
                    .italic()
                    .text_size(px(13.))
                    .line_height(px(20.))
                    .text_color(colors.subtle)
                    .child(full_text),
            )
        })
        .into_any_element()
}

fn render_tool_row(
    index: usize,
    item: &TranscriptItem,
    is_expanded: bool,
    theme: &'static MobileTheme,
    screen: TranscriptTarget,
) -> AnyElement {
    let colors = theme.colors;
    let style = theme.activity;
    let status = match item.tool_review.as_ref().map(|review| review.state) {
        Some(ToolReviewState::Reviewing) => {
            Some((MobileIcon::Shield, colors.warning, "Awaiting approval"))
        }
        Some(ToolReviewState::Blocked) => Some((MobileIcon::XCircle, colors.warning, "Rejected")),
        _ => match item.tool_execution_state() {
            Some(ToolExecutionState::Failed) => Some((MobileIcon::XCircle, colors.error, "Failed")),
            Some(ToolExecutionState::Running) => {
                Some((MobileIcon::SpinnerGap, colors.indicator, "Running"))
            }
            Some(ToolExecutionState::Succeeded) => {
                Some((MobileIcon::CheckCircle, colors.success, "Succeeded"))
            }
            _ => None,
        },
    };
    let command = item
        .tool_details
        .as_ref()
        .and_then(|details| details.execution_command())
        .map(|command| command_label(&command));
    let raw_summary = item
        .tool_presentation
        .as_ref()
        .map(|presentation| presentation.path().to_owned())
        .filter(|path| !path.is_empty())
        .or_else(|| {
            item.tool_details
                .as_ref()
                .map(|details| details.summary())
                .filter(|summary| !summary.is_empty())
        })
        .unwrap_or_else(|| item.label.clone());
    let summary = strip_duplicate_tool_prefix(&item.label, &raw_summary).to_owned();

    let counts = item.tool_presentation.as_ref().and_then(|presentation| {
        let (add, del) = presentation.counts();
        (add > 0 || del > 0).then_some((add, del))
    });

    let detail_text = build_tool_detail_text(item);
    let has_details = !detail_text.is_empty();

    let label = command.as_deref().unwrap_or(&summary);
    let status_label = status.map_or("No result", |(_, _, label)| label);
    let title = if has_details {
        style
            .activation_row(
                ("tool-toggle", index),
                format!(
                    "{} {label} details. {status_label}",
                    if is_expanded { "Collapse" } else { "Expand" },
                ),
                move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = screen.update(cx, |this, cx| {
                        this.toggle_disclosure(Disclosure::Item(index), cx)
                    });
                },
            )
            .aria_expanded(is_expanded)
    } else {
        style
            .row(("tool-toggle", index))
            .aria_label(format!("{label}. {status_label}"))
    };
    let slot = style
        .icon_slot()
        .when_some(status, |slot, (glyph, color, _)| {
            slot.text_color(color).child(icon(glyph, px(16.)))
        });
    let (row, heading) = if let Some(command) = command {
        (
            style.command(),
            style.command_heading(title, slot, &command, is_expanded, MONO_FONT_FAMILY),
        )
    } else {
        (
            style.group(),
            title
                .child(slot)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(style.body_small)
                        .line_height(style.line_body)
                        .text_color(colors.text)
                        .child(summary),
                )
                .when_some(counts, |row, (add, del)| {
                    row.child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(style.gap)
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(style.body_small)
                            .when(add > 0, |counts| {
                                counts.child(
                                    div().text_color(colors.success).child(format!("+{add}")),
                                )
                            })
                            .when(del > 0, |counts| {
                                counts
                                    .child(div().text_color(colors.error).child(format!("-{del}")))
                            }),
                    )
                }),
        )
    };
    row.child(heading)
        .when(is_expanded && has_details, |container| {
            let fenced = format!("```text\n{}\n```", detail_text.replace("```", "``\\`"));
            container.child(
                div().ml(style.indent()).mt(style.gap).child(
                    TextView::markdown(("tool-detail", index), fenced)
                        .style(theme.text_view_style())
                        .selectable(true)
                        .w_full()
                        .min_w_0(),
                ),
            )
        })
        .into_any_element()
}

fn strip_duplicate_tool_prefix<'a>(label: &str, summary: &'a str) -> &'a str {
    let trimmed = summary.trim();
    let label_len = label.len();
    if label_len > 0
        && trimmed.len() > label_len
        && trimmed
            .get(..label_len)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(label))
    {
        let rest = &trimmed[label_len..];
        if rest.starts_with(char::is_whitespace) {
            return rest.trim_start();
        }
    }
    trimmed
}

fn build_tool_detail_text(item: &TranscriptItem) -> String {
    let mut parts = Vec::new();
    let args = item.complete_text();
    if !args.trim().is_empty() {
        parts.push(args.trim().to_owned());
    }
    if !item.tool_output.trim().is_empty() {
        parts.push(item.tool_output.trim().to_owned());
    }
    if parts.is_empty()
        && let Some(details) = &item.tool_details
    {
        let inspection = details.inspection_text();
        if !inspection.trim().is_empty() {
            parts.push(inspection.trim().to_owned());
        }
    }
    parts.join("\n\n")
}

fn render_error_row(
    index: usize,
    item: &TranscriptItem,
    theme: &'static MobileTheme,
) -> AnyElement {
    let colors = theme.colors;
    div()
        .id(("error-row", index))
        .w_full()
        .px(px(12.))
        .py(px(6.))
        .child(
            div()
                .w_full()
                .rounded(px(10.))
                .bg(colors.panel)
                .border_1()
                .border_color(colors.error.alpha(0.55))
                .px(px(12.))
                .py(px(10.))
                .flex()
                .items_start()
                .gap(px(10.))
                .child(
                    div()
                        .pt(px(2.))
                        .text_color(colors.error)
                        .child(icon(MobileIcon::WarningCircle, px(16.))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.error)
                                .child(if item.label.is_empty() {
                                    "Error".to_owned()
                                } else {
                                    item.label.clone()
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(14.))
                                .line_height(px(20.))
                                .text_color(colors.text)
                                .child(item.complete_text()),
                        ),
                ),
        )
        .into_any_element()
}

fn render_notice_row(
    index: usize,
    item: &TranscriptItem,
    theme: &'static MobileTheme,
) -> AnyElement {
    let colors = theme.colors;
    div()
        .id(("notice-row", index))
        .w_full()
        .px(px(16.))
        .py(px(6.))
        .flex()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .pt(px(2.))
                .text_color(colors.muted)
                .child(icon(MobileIcon::Info, px(15.))),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(colors.muted)
                .child(item.complete_text()),
        )
        .into_any_element()
}

fn render_compaction_row(
    index: usize,
    state: CompactionState,
    item: &TranscriptItem,
    theme: &'static MobileTheme,
) -> AnyElement {
    let colors = theme.colors;
    let color = match state {
        CompactionState::Completed => colors.success,
        CompactionState::Unconfirmed => colors.muted,
        CompactionState::Failed => colors.error,
        CompactionState::Aborted | CompactionState::Interrupted => colors.muted,
    };
    let text = if item.text.trim().is_empty() {
        state.label().to_owned()
    } else {
        item.text.clone()
    };
    div()
        .id(("compaction-row", index))
        .w_full()
        .px(px(16.))
        .py(px(6.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_color(color)
        .child(icon(MobileIcon::Info, px(15.)))
        .child(div().text_size(px(13.)).child(text))
        .into_any_element()
}

fn render_run_footer(theme: &'static MobileTheme, status: RunStatus) -> AnyElement {
    let colors = theme.colors;
    div()
        .w_full()
        .px(px(16.))
        .pt(px(4.))
        .pb(px(8.))
        .flex()
        .items_center()
        .gap(px(8.))
        .child(div().size(px(7.)).rounded_full().bg(match status {
            RunStatus::Failed => colors.error,
            RunStatus::NeedsInput => colors.warning,
            _ => colors.indicator,
        }))
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors.muted)
                .child(status.label()),
        )
        .into_any_element()
}
