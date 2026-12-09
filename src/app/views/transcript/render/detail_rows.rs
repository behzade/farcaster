use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::text::TextViewState;

use crate::{
    app::{FarcasterApp, ui::theme::theme},
    conversation::{TranscriptItem, TranscriptKind},
};

use super::{
    disclosure_detail, fenced_text, selectable_text, selectable_text_state, technical_text,
    transcript_title_row, with_file_links,
};

pub(super) fn render_compaction(font_scale: f32, key: usize, item: &TranscriptItem) -> AnyElement {
    use crate::{
        app::ui::{
            assets::AppIcon,
            grid,
            primitives::{AppIconSize, app_icon},
        },
        conversation::CompactionState,
    };
    let TranscriptKind::Compaction(status) = item.kind else {
        unreachable!()
    };
    let (icon, color) = match status {
        CompactionState::Completed => (AppIcon::CheckCircle, theme().colors.success),
        CompactionState::Unconfirmed => (AppIcon::WarningCircle, theme().colors.muted),
        CompactionState::Failed => (AppIcon::WarningCircle, theme().colors.error),
        CompactionState::Aborted | CompactionState::Interrupted => {
            (AppIcon::Stop, theme().colors.muted)
        }
    };
    div()
        .id(("compaction-row", key))
        .role(gpui::Role::Status)
        .a11y_synthetic_children({
            let text = item.text.clone();
            move |builder| {
                builder
                    .parent_node()
                    .set_live(gpui::accesskit::Live::Polite);
                builder.parent_node().set_value(text.clone());
            }
        })
        .w_full()
        .px(grid::transcript_inset())
        .py(theme().space.xs)
        .flex()
        .items_start()
        .gap(theme().space.xs)
        .text_color(color)
        .child(grid::icon_slot().child(app_icon(icon, AppIconSize::Inline)))
        .child(
            selectable_text(font_scale, ("compaction-text", key), &item.text)
                .text_size(theme().type_scale.body_small * font_scale)
                .line_height(theme().type_scale.line_body * font_scale)
                .min_w_0()
                .flex_1(),
        )
        .into_any_element()
}

pub(super) fn render_agent_message(
    font_scale: f32,
    key: usize,
    item: &TranscriptItem,
    expanded: bool,
    markdown_state: Option<Entity<TextViewState>>,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let (details, fallback) = match item.kind {
        TranscriptKind::PeerMessage => ("worker message", "Message received"),
        _ => ("subagent result", "Subagent finished"),
    };
    let summary = item
        .text
        .lines()
        .next()
        .filter(|line| !line.trim().is_empty())
        .unwrap_or(fallback)
        .chars()
        .take(160)
        .collect::<String>();
    div()
        .id(("agent-result-row", key))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().size(2.0))
        .flex()
        .flex_col()
        .child(
            transcript_title_row(
                ("agent-result-title", key),
                expanded,
                true,
                format!("{details} details for {}: {summary}", item.label),
                key,
                entity.clone(),
            )
            .child(
                div()
                    .text_size(theme().type_scale.body_small * font_scale)
                    .text_color(theme().colors.muted)
                    .child(item.label.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(theme().type_scale.body_small * font_scale)
                    .text_color(theme().colors.text)
                    .child(summary),
            ),
        )
        .when_some(markdown_state, |row, state| {
            row.child(
                disclosure_detail()
                    .id(("agent-result-detail-scroll", key))
                    .max_h(theme().layout.tool_max_height)
                    .overflow_y_scroll()
                    .border_l(theme().border)
                    .border_color(theme().colors.indicator)
                    .pl(theme().space.sm)
                    .py(theme().space.xs)
                    .child(
                        with_file_links(selectable_text_state(font_scale, &state), entity)
                            .text_color(theme().colors.muted),
                    ),
            )
        })
        .into_any_element()
}

pub(super) fn render_error(
    font_scale: f32,
    key: usize,
    item: &TranscriptItem,
    expanded: bool,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let has_details = !item.tool_output.is_empty();
    div()
        .id(("error-row", key))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().space.sm)
        .flex()
        .flex_col()
        .child(
            transcript_title_row(
                ("error-title", key),
                expanded,
                has_details,
                format!("technical details for {}", item.label),
                key,
                entity.clone(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(theme().space.xs)
                    .child(
                        div()
                            .text_size(theme().type_scale.caption * font_scale)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme().colors.error)
                            .child(item.label.clone()),
                    )
                    .child(
                        with_file_links(
                            selectable_text(font_scale, ("error-text", key), &item.text),
                            entity,
                        )
                        .text_color(theme().colors.error),
                    ),
            ),
        )
        .when(expanded && has_details, |error| {
            error.child(
                disclosure_detail().child(
                    technical_text(
                        font_scale,
                        ("error-details", key),
                        fenced_text(&item.tool_output),
                    )
                    .text_color(theme().colors.muted),
                ),
            )
        })
        .into_any_element()
}

fn thinking_source(item: &TranscriptItem) -> &str {
    item.stream_chunks
        .first()
        .map_or(item.text.as_str(), |chunk| chunk.as_ref())
}

pub(in crate::app::views::transcript) fn thinking_preview(item: &TranscriptItem) -> &str {
    thinking_source(item).lines().next().unwrap_or("Thinking…")
}

pub(in crate::app::views::transcript) fn thinking_preview_emphasis(preview: &str) -> (&str, bool) {
    let trimmed = preview.trim();
    trimmed
        .strip_prefix("**")
        .and_then(|text| text.strip_suffix("**"))
        .filter(|text| !text.is_empty())
        .map_or((preview, false), |text| (text, true))
}

fn thinking_has_non_whitespace(text: &str) -> bool {
    text.chars().any(|character| !character.is_whitespace())
}

pub(in crate::app::views::transcript) fn thinking_has_details(item: &TranscriptItem) -> bool {
    if thinking_source(item)
        .split_once('\n')
        .is_some_and(|(_, rest)| thinking_has_non_whitespace(rest))
    {
        return true;
    }
    !item.stream_chunks.is_empty()
        && (item
            .stream_chunks
            .iter()
            .skip(1)
            .any(|chunk| thinking_has_non_whitespace(chunk))
            || thinking_has_non_whitespace(&item.text))
}

pub(super) fn render_thinking(
    font_scale: f32,
    key: usize,
    item: &TranscriptItem,
    expanded: bool,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let has_details = thinking_has_details(item);
    let (preview, emphasized) = thinking_preview_emphasis(thinking_preview(item));
    let preview = preview.to_owned();
    div()
        .id(("thinking-row", key))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().size(2.0))
        .flex()
        .flex_col()
        .child(
            transcript_title_row(
                ("thinking-title", key),
                expanded,
                has_details,
                "thinking details".into(),
                key,
                entity.clone(),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .italic()
                    .text_size(theme().type_scale.body_small * font_scale)
                    .text_color(theme().colors.subtle)
                    .when(emphasized, |preview| {
                        preview.font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(preview),
            ),
        )
        .when(expanded && has_details, |row| {
            let _timing = crate::app::infrastructure::performance::OperationTiming::new(
                crate::app::infrastructure::performance::OperationKind::ThinkingAssembly,
                item.stream_chunks.len(),
            );
            row.child(
                disclosure_detail().child(
                    with_file_links(
                        selectable_text(font_scale, ("thinking-text", key), item.complete_text()),
                        entity,
                    )
                    .italic()
                    .text_color(theme().colors.subtle),
                ),
            )
        })
        .into_any_element()
}
