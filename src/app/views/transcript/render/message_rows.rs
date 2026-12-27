use std::{borrow::Cow, sync::Arc};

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
    utility::persistent_vec::PersistentVec,
};

use super::{
    TranscriptRow, item_color, links::with_transcript_images, message_follows_tool,
    selectable_text, selectable_text_state, technical_text, with_file_links,
};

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

pub(super) fn render_message(
    font_scale: f32,
    row: TranscriptRow,
    items: &PersistentVec<Arc<TranscriptItem>>,
    markdown_state: Option<Entity<TextViewState>>,
    markdown_style: Option<TextViewStyle>,
    entity: WeakEntity<FarcasterApp>,
    cx: &gpui::App,
) -> AnyElement {
    let t = theme();
    let key = row.key();
    let item = &items[key];
    let (outer, first, last) = match row {
        TranscriptRow::MessageChunk {
            block, first, last, ..
        }
        | TranscriptRow::StreamChunk {
            chunk: block,
            first,
            last,
            ..
        } => (
            div().id(format!("transcript-row-{key}-{block}")),
            first,
            last,
        ),
        _ => (div().id(("transcript-row", key)), true, true),
    };
    let text = markdown_state.map_or_else(
        || selectable_text(font_scale, ("transcript-text", key), &item.text),
        |state| selectable_text_state(font_scale, &state),
    );
    let text = match markdown_style {
        Some(style) => text.style(super::scaled_markdown_style(style, font_scale)),
        None => text,
    };
    let attachments =
        (first && item.has_attachments()).then(|| render_attachments(key, item, entity.clone()));
    let actions = item
        .git
        .as_ref()
        .filter(|_| last && !item.streaming)
        .map(|git| super::git::controls(key, git, entity.clone()));
    let text = align_message_text(with_transcript_images(text, entity, cx), item)
        .text_color(item_color(item));
    let outer = outer
        .w_full()
        .px(crate::app::ui::grid::transcript_inset())
        .when_some(invocation_tooltip_text(item), |row, tooltip| {
            row.app_tooltip(tooltip.clone())
        });
    let user = item.kind == TranscriptKind::User;
    let show_label = item.kind == TranscriptKind::PeerMessage || (user && !item.label.is_empty());
    let label = (first && show_label).then(|| peer_label(font_scale, &item.label));

    if user {
        let starts_group = first && (key == 0 || items[key - 1].kind != TranscriptKind::User);
        // Keep chunks aligned. Markdown tables need a definite width to lay out columns.
        let full_width = !first || !last || has_table_separator(&item.text);
        let radius = t.size(10.);
        let bubble = div()
            .min_w_0()
            .max_w_full()
            .when(full_width, |bubble| bubble.w_full())
            .px(t.size(14.))
            .bg(t.colors.highlight)
            .when(first, |bubble| bubble.pt(t.size(10.)).rounded_t(radius))
            .when(!first, |bubble| bubble.pt(t.space.xs))
            .when(last, |bubble| bubble.pb(t.size(10.)).rounded_b(radius))
            .children(label)
            .children(attachments)
            .child(text.font_weight(FontWeight::NORMAL));
        #[cfg(test)]
        let bubble = bubble.debug_selector(move || format!("user-bubble-{key}"));
        return outer
            .flex()
            .justify_end()
            .when(starts_group, |row| {
                row.pt(if key == 0 { t.space.sm } else { t.size(20.) })
            })
            .when(last, |row| row.pb(t.space.sm))
            .child(bubble)
            .into_any_element();
    }

    let bottom = if matches!(row, TranscriptRow::Item { .. }) {
        t.space.sm
    } else {
        t.space.md
    };
    outer
        .pt(if first { t.space.sm } else { t.space.xs })
        .when(last, |row| row.pb(bottom))
        .when(message_follows_tool(row, items), |row| row.mt(t.space.md))
        .children(label)
        .children(attachments)
        .child(text)
        .children(actions)
        .into_any_element()
}

fn has_table_separator(text: &str) -> bool {
    text.contains('|')
        && text.split(['\n', '\r']).skip(1).any(|line| {
            line.contains('-')
                && line
                    .trim_matches([' ', '\t', '>', '|', '-', ':'])
                    .is_empty()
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
