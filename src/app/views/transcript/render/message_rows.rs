use std::borrow::Cow;

use farcaster_chat_ui::rtl::is_rtl_paragraph;
use gpui::{
    AnyElement, Entity, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};
use gpui_component::text::{TextView, TextViewState, TextViewStyle};
use markdown::mdast::Node;

use crate::{
    app::{
        FarcasterApp,
        composer::prompt_fragments::invocation_token,
        ui::{
            primitives::AppTooltip as _,
            theme::{FARSI_FONT_FAMILY, theme},
        },
        views::transcript::attachments::render_attachments,
    },
    conversation::{TranscriptItem, TranscriptKind},
};

use super::links::with_transcript_images;

use super::{item_color, selectable_text, selectable_text_state, technical_text, with_file_links};

pub(super) fn render_invocation(
    font_scale: f32,
    key: usize,
    item: &TranscriptItem,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    let skill = invocation_kind(&item.text, invocation_resolution(item)) == "Skill";
    let tooltip = invocation_tooltip_text(item);
    div()
        .id(("invocation-row", key))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().space.sm)
        .flex()
        .flex_col()
        .when(item.has_attachments(), |row| {
            row.child(render_attachments(key, item, entity.clone()))
        })
        .child(
            with_file_links(
                technical_text(font_scale, ("invocation-name", key), item.text.clone()),
                entity,
            )
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if skill {
                theme().colors.skill
            } else {
                theme().colors.accent
            }),
        )
        .when_some(tooltip, |row, tooltip| row.app_tooltip(tooltip.clone()))
        .into_any_element()
}

pub(in crate::app::views::transcript) fn invocation_kind(
    display: &str,
    resolved: &str,
) -> &'static str {
    let count = display
        .split_whitespace()
        .filter(|token| {
            token
                .strip_prefix('$')
                .is_some_and(|name| name.chars().any(|character| character.is_ascii_lowercase()))
        })
        .count();
    if count > 1 {
        "Stack"
    } else if resolved.contains("<skill name=") {
        "Skill"
    } else if resolved.is_empty() {
        "Invocation"
    } else {
        "Prompt"
    }
}

pub(super) fn invocation_resolution(item: &TranscriptItem) -> &str {
    item.invocation.as_deref().unwrap_or_default()
}

fn invocation_tooltip_text(item: &TranscriptItem) -> Option<String> {
    const MAX_PREVIEW_CHARS: usize = 320;

    let resolved = item.invocation.as_deref()?.trim();
    if resolved.is_empty() {
        return None;
    }
    let mut characters = resolved
        .split_whitespace()
        .flat_map(|word| std::iter::once(' ').chain(word.chars()))
        .skip(1);
    let mut preview = characters
        .by_ref()
        .take(MAX_PREVIEW_CHARS)
        .collect::<String>();
    if characters.next().is_some() {
        preview.push('…');
    }
    Some(format!(
        "{} expansion: {preview}",
        invocation_kind(&item.text, resolved)
    ))
}

pub(super) fn resolved_contains_skill(resolved: &str) -> bool {
    resolved.contains("<skill name=")
}

pub(in crate::app::views::transcript) fn is_mixed_invocation_message(
    display: &str,
    resolved: &str,
) -> bool {
    display.split_whitespace().any(|token| {
        if resolved_contains_skill(resolved) {
            !is_invocation_token(token)
        } else {
            !is_prompt_invocation_token(token)
        }
    })
}

fn is_invocation_token(token: &str) -> bool {
    invocation_token(token)
        .strip_prefix('$')
        .is_some_and(is_invocation_name)
}

fn is_prompt_invocation_token(token: &str) -> bool {
    invocation_token(token)
        .strip_prefix('$')
        .is_some_and(|name| {
            is_invocation_name(name) && name.chars().any(|character| character.is_ascii_lowercase())
        })
}

fn is_invocation_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().all(|character| {
            character.is_ascii_lowercase()
                || character.is_ascii_digit()
                || matches!(character, ':' | '_' | '-')
        })
}

fn skill_names(resolved: &str) -> Vec<&str> {
    resolved
        .match_indices("<skill name=\"")
        .filter_map(|(start, marker)| {
            let name = &resolved[start + marker.len()..];
            name.split_once('"').map(|(name, _)| name)
        })
        .collect()
}

pub(in crate::app::views::transcript) fn highlighted_invocation_markdown(
    display: &str,
    resolved: &str,
) -> String {
    let skill_names = skill_names(resolved);
    display
        .split_inclusive(char::is_whitespace)
        .map(|chunk| {
            let token = chunk.trim_end_matches(char::is_whitespace);
            let invocation = invocation_token(token);
            let suffix = &chunk[invocation.len()..];
            let name = invocation.strip_prefix('$').unwrap_or_default();
            let bare_name = name.strip_prefix("skill:").unwrap_or(name);
            let recognized = if resolved_contains_skill(resolved) {
                skill_names.contains(&bare_name)
            } else {
                is_prompt_invocation_token(token)
            };
            if recognized {
                format!("`{invocation}`{suffix}")
            } else {
                chunk.to_owned()
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_message(
    window: &gpui::Window,
    font_scale: f32,
    key: usize,
    item: &TranscriptItem,
    follows_tool: bool,
    markdown_state: Option<Entity<TextViewState>>,
    markdown_style: Option<TextViewStyle>,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let user = item.kind == TranscriptKind::User;
    let text = markdown_state.map_or_else(
        || selectable_text(font_scale, ("transcript-text", key), &item.text),
        |state| selectable_text_state(font_scale, &state),
    );
    let text = match markdown_style {
        Some(style) => text.style(super::scaled_markdown_style(style, font_scale)),
        None => text,
    };
    if user
        && !item.has_attachments()
        && item.label.is_empty()
        && item.invocation.is_none()
        && !item.text.is_empty()
        && item.text.chars().take(100).count() < 100
        && !item.text.contains(['\n', '\r'])
    {
        let t = theme();
        let size = t.type_scale.reading * font_scale;
        let padding = t.size(14.);
        let mut font = crate::app::ui::theme::ui_font();
        if is_rtl_paragraph(&item.text) {
            font.family = FARSI_FONT_FAMILY.into();
        }
        let width = window
            .text_system()
            .layout_line(
                item.text.as_str(),
                size,
                &[gpui::TextRun {
                    len: item.text.len(),
                    font,
                    color: t.colors.text.into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }],
                None,
            )
            .width;
        return div()
            .id(("transcript-row", key))
            .w_full()
            .flex()
            .justify_end()
            .px(crate::app::ui::grid::transcript_inset())
            .pt(if key == 0 { t.space.sm } else { t.size(20.) })
            .pb(t.space.sm)
            .child(
                div()
                    .min_w_0()
                    .w(width.ceil() + padding * 2. + t.size(2.))
                    .max_w_full()
                    .px(padding)
                    .py(t.size(10.))
                    .rounded(t.size(10.))
                    .bg(t.colors.highlight)
                    .child(
                        render_message_text(text, item, entity, cx).font_weight(FontWeight::NORMAL),
                    ),
            )
            .into_any_element();
    }
    let tooltip = invocation_tooltip_text(item);
    div()
        .id(("transcript-row", key))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().space.sm)
        .when(user, |row| {
            row.mt(theme().space.sm)
                .py(theme().space.md)
                .bg(theme().colors.highlight)
        })
        .when(follows_tool, |row| {
            row.mt(theme().space.md).pt(theme().space.sm)
        })
        .when_some(tooltip, |row, tooltip| row.app_tooltip(tooltip.clone()))
        .when(
            item.kind == TranscriptKind::PeerMessage || (user && !item.label.is_empty()),
            |row| row.child(peer_label(font_scale, &item.label)),
        )
        .when(item.has_attachments(), |row| {
            row.child(render_attachments(key, item, entity.clone()))
        })
        .child(render_message_text(text, item, entity, cx))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_message_chunk(
    font_scale: f32,
    key: usize,
    block: usize,
    item: &TranscriptItem,
    first: bool,
    last: bool,
    follows_tool: bool,
    markdown_state: Entity<TextViewState>,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let user = item.kind == TranscriptKind::User;
    div()
        .id(format!("transcript-row-{key}-{block}"))
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .when(user, |row| row.bg(theme().colors.highlight))
        .when(first, |row| row.pt(theme().space.sm))
        .when(first && user, |row| {
            row.mt(theme().space.sm).pt(theme().space.md)
        })
        .when(first && follows_tool, |row| {
            row.mt(theme().space.md).pt(theme().space.sm)
        })
        .when(!first, |row| row.pt(theme().space.xs))
        .when(last, |row| row.pb(theme().space.md))
        .when(
            first && (item.kind == TranscriptKind::PeerMessage || (user && !item.label.is_empty())),
            |row| row.child(peer_label(font_scale, &item.label)),
        )
        .when(first && item.has_attachments(), |row| {
            row.child(render_attachments(key, item, entity.clone()))
        })
        .child(render_message_text(
            selectable_text_state(font_scale, &markdown_state),
            item,
            entity,
            cx,
        ))
        .into_any_element()
}

fn render_message_text(
    text: TextView,
    item: &TranscriptItem,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> TextView {
    align_message_text(with_transcript_images(text, entity, cx), item)
        .text_color(item_color(item))
        .when(item.kind == TranscriptKind::User, |text| {
            text.font_weight(FontWeight::MEDIUM)
        })
}

fn align_message_text(text: TextView, item: &TranscriptItem) -> TextView {
    // Frozen stream chunks precede item.text, which holds only the live tail.
    let source = if item.stream_chunks.is_empty() {
        Cow::Borrowed(item.text.as_str())
    } else {
        Cow::Owned(item.complete_text())
    };
    let rtl = is_rtl_paragraph(&source)
        && !source.contains("```")
        && !(source.contains("~~~")
            && markdown::to_mdast(&source, &markdown::ParseOptions::gfm())
                .is_ok_and(|root| contains_tilde_fence(&root, &source)));
    text.when(rtl, |text| text.text_right().font_family(FARSI_FONT_FAMILY))
}

fn contains_tilde_fence(node: &Node, source: &str) -> bool {
    match node {
        Node::Code(code) => code
            .position
            .as_ref()
            .is_some_and(|position| source[position.start.offset..].starts_with("~~~")),
        _ => node.children().is_some_and(|children| {
            children
                .iter()
                .any(|child| contains_tilde_fence(child, source))
        }),
    }
}

fn peer_label(font_scale: f32, label: &str) -> impl gpui::IntoElement {
    div()
        .mb(theme().size(7.0))
        .text_size(theme().type_scale.caption * font_scale)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme().colors.muted)
        .child(label.to_owned())
}

#[cfg(test)]
#[path = "message_rows_tests.rs"]
mod tests;
