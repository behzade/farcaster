use crate::app::ui::primitives::ContextMenuExt as _;
use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use gpui::{
    AnyElement, ClipboardItem, Div, Entity, FontWeight, HighlightStyle, InteractiveElement as _,
    IntoElement as _, Overflow, ParentElement as _, Pixels, Stateful, StyleRefinement, Styled as _,
    WeakEntity, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    menu::PopupMenuItem,
    text::{TextView, TextViewState, TextViewStyle},
};

use crate::{
    app::ui::layout::ChatColumn,
    app::ui::primitives::{
        ButtonTone, ContextMenuTrigger, button, disclosure_detail, disclosure_title_row,
    },
    app::ui::theme::{Appearance, MONO_FONT_FAMILY, appearance, highlight_theme, theme},
    app::{
        FarcasterApp,
        ui::keyboard::{AddSelectionToChat, CopySelection},
        views::transcript::{
            list::{self, TranscriptListState, transcript_list_grouped},
            markdown::{MarkdownStateKey, TranscriptMarkdownCache},
        },
    },
    conversation::{self, TranscriptItem, TranscriptKind},
    utility::persistent_vec::{Indexed, PersistentVec},
};

#[path = "render/chunking.rs"]
mod chunking;
#[path = "render/copy_code.rs"]
mod copy_code;
#[path = "render/detail_rows.rs"]
mod detail_rows;
#[path = "render/git.rs"]
mod git;
#[path = "render/links.rs"]
mod links;
#[path = "render/message_rows.rs"]
mod message_rows;
#[path = "render/review.rs"]
mod review;
use crate::reviews::artifact as review_artifact;
#[path = "render/rows.rs"]
mod rows;
#[path = "render/tool_rows.rs"]
mod tool_rows;

use chunking::*;
#[cfg(test)]
pub(super) use chunking::{
    MARKDOWN_CHUNK_HARD_BYTES, markdown_chunk_text, markdown_chunks, markdown_fence,
    markdown_fence_closes,
};
pub(super) use chunking::{MarkdownChunk, chunk_text_with_structure};
use detail_rows::{render_agent_message, render_error, render_thinking};
#[allow(unused_imports)]
pub(super) use detail_rows::{thinking_has_details, thinking_preview, thinking_preview_emphasis};
use links::with_file_links;
#[allow(unused_imports)]
pub(super) use message_rows::{
    highlighted_invocation_markdown, invocation_kind, is_mixed_invocation_message,
};
use message_rows::{render_invocation, render_message};
#[cfg(test)]
pub(super) use rows::matching_item_prefix;
pub(crate) use rows::*;
use tool_rows::{render_activity_group, render_tool};

#[derive(Clone)]
pub(crate) struct TranscriptViewport {
    pub(crate) column: ChatColumn,
    pub(in crate::app) switch_trace: Option<(
        std::sync::Arc<crate::app::infrastructure::performance::SwitchPaintTrace>,
        bool,
    )>,
    pub(crate) font_scale: f32,
    pub(crate) following: bool,
    pub(crate) unseen: usize,
    pub(crate) tail_reserve: Pixels,
    pub(crate) show_working: bool,
}

pub(crate) fn loading_history(column: ChatColumn) -> AnyElement {
    div()
        .debug_selector(|| "transcript-loading".into())
        .size_full()
        .bg(theme().colors.canvas)
        .child(
            column
                .content()
                .py(theme().space.md)
                .text_size(theme().type_scale.body_small)
                .text_color(theme().colors.muted)
                .child("Loading history…"),
        )
        .into_any_element()
}

pub(crate) fn loading_earlier(column: ChatColumn, height: Pixels) -> AnyElement {
    farcaster_chat_ui::list::earlier_history_gap(height)
        .child(
            column
                .content()
                .py(theme().space.sm)
                .text_size(theme().type_scale.body_small)
                .text_color(theme().colors.muted)
                .child(farcaster_chat_ui::list::LOADING_EARLIER),
        )
        .into_any_element()
}

fn working_status(font_scale: f32) -> Div {
    div()
        .debug_selector(|| "transcript-working".into())
        .px(crate::app::ui::grid::transcript_inset())
        .py(theme().size(2.0))
        .text_size(theme().type_scale.body_small * font_scale)
        .line_height(theme().type_scale.line_body * font_scale)
        .text_color(theme().colors.muted)
        .child("Working…")
}

pub(crate) fn with_saved_position_notice(column: ChatColumn, document: AnyElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            column.content()
                .debug_selector(|| "transcript-position-unavailable".into())
                .flex_none()
                .py(theme().space.sm)
                .text_size(theme().type_scale.body_small)
                .text_color(theme().colors.muted)
                .child("Your saved position is unavailable. Showing the saved part of this conversation."),
        )
        .child(div().flex_1().min_h_0().child(document))
        .into_any_element()
}

pub(super) fn expanded_by_default(
    _row: TranscriptRow,
    _items: &(impl Indexed<Arc<TranscriptItem>> + ?Sized),
) -> bool {
    false
}

pub(super) fn resolved_expanded(
    row: TranscriptRow,
    items: &(impl Indexed<Arc<TranscriptItem>> + ?Sized),
    disclosure_states: &std::collections::HashMap<usize, bool>,
) -> bool {
    disclosure_states
        .get(&row.disclosure_key())
        .copied()
        .unwrap_or_else(|| {
            (matches!(row, TranscriptRow::ActivityGroup { .. })
                && (row.item_start()..row.item_end())
                    .any(|index| disclosure_states.get(&index) == Some(&true)))
                || expanded_by_default(row, items)
        })
}

pub(super) fn message_follows_tool(
    row: TranscriptRow,
    items: &(impl Indexed<Arc<TranscriptItem>> + ?Sized),
) -> bool {
    let is_first_assistant_row = match row {
        TranscriptRow::Item { index, .. } => items
            .get(index)
            .is_some_and(|item| item.kind == TranscriptKind::Assistant),
        TranscriptRow::MessageChunk { first, .. } | TranscriptRow::StreamChunk { first, .. } => {
            first
        }
        TranscriptRow::ActivityGroup { .. } | TranscriptRow::Review { .. } => false,
    };
    is_first_assistant_row
        && (0..row.item_start())
            .rev()
            .filter_map(|index| items.get(index))
            .find(|item| item.kind != TranscriptKind::Thinking)
            .is_some_and(|item| item.kind == TranscriptKind::Tool)
}

pub(super) fn copy_transcript_row_range(
    items: &PersistentVec<Arc<TranscriptItem>>,
    rows: &PersistentVec<TranscriptRow>,
    range: std::ops::RangeInclusive<usize>,
) -> String {
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .skip(*range.start())
        .take(range.end().saturating_sub(*range.start()).saturating_add(1))
        .flat_map(|row| row.item_start()..row.item_end())
        .filter(|index| seen.insert(*index))
        .map(|index| copy_transcript_items(items, index..=index))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn selection_group_start(rows: &PersistentVec<TranscriptRow>, index: usize) -> usize {
    let Some(key) = rows.get(index).map(TranscriptRow::key) else {
        return index;
    };
    let mut start = index;
    while start > 0 && rows[start - 1].key() == key {
        start -= 1;
    }
    start
}

pub(in crate::app) fn transcript_scratch_text(
    items: &PersistentVec<Arc<TranscriptItem>>,
) -> String {
    let mut sections = Vec::new();
    for row in project_rows(items).iter() {
        if matches!(
            row,
            TranscriptRow::MessageChunk { first: false, .. }
                | TranscriptRow::StreamChunk { first: false, .. }
        ) {
            continue;
        }
        if let TranscriptRow::ActivityGroup { start, len, .. } = *row {
            let summary = tool_rows::activity_summary(
                items.iter_range(start..start + len).map(AsRef::as_ref),
            );
            if summary.is_empty() {
                sections.push(format!(
                    "## Thinking\n\n{}",
                    copy_transcript_items(items, start..=start + len - 1),
                ));
            } else {
                sections.push(format!("## Activity\n\n{summary}"));
            }
            continue;
        }
        let index = row.item_start();
        let item = &items[index];
        let (label, text) = match item.kind {
            TranscriptKind::Tool => ("Tool", tool_rows::tool_summary(item)),
            TranscriptKind::Thinking => ("Thinking", thinking_preview(item).to_owned()),
            TranscriptKind::User => ("You", copy_transcript_items(items, index..=index)),
            TranscriptKind::Assistant => ("Assistant", copy_transcript_items(items, index..=index)),
            _ => (
                item.label.as_str(),
                copy_transcript_items(items, index..=index),
            ),
        };
        if !text.trim().is_empty() {
            sections.push(format!("## {label}\n\n{text}"));
        }
    }
    sections.join("\n\n")
}

pub(super) fn copy_transcript_items(
    items: &PersistentVec<Arc<TranscriptItem>>,
    range: std::ops::RangeInclusive<usize>,
) -> String {
    range
        .filter_map(|index| items.get(index))
        .map(|item| {
            let mut text = item
                .tool_details
                .as_ref()
                .map_or_else(|| item.complete_text(), |details| details.inspection_text());
            if !item.images.is_empty() {
                let label = if item.images.len() == 1 {
                    "[Image attachment]".to_owned()
                } else {
                    format!("[{} image attachments]", item.images.len())
                };
                if text.trim().is_empty() {
                    text = label;
                } else {
                    text.push_str("\n\n");
                    text.push_str(&label);
                }
            }
            for file in item.files.iter() {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(&format!("[{}](<{}>)", file.name, file.path.display()));
            }
            if !text.trim().is_empty() {
                text
            } else if !item.tool_output.trim().is_empty() {
                item.tool_output.clone()
            } else {
                item.label.clone()
            }
        })
        .filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

#[allow(clippy::too_many_arguments)]
fn build_list(
    list_state: &TranscriptListState,
    viewport: TranscriptViewport,
    rows: std::sync::Arc<PersistentVec<TranscriptRow>>,
    conversation: Arc<crate::reviews::presentation::TranscriptPresentation>,
    disclosure_states: std::collections::HashMap<usize, bool>,
    file_trees: std::collections::HashMap<usize, crate::app::ui::change_tree::ChangeTreeState>,
    markdown_cache: TranscriptMarkdownCache,
    entity: WeakEntity<FarcasterApp>,
) -> list::TranscriptList {
    let font_scale = viewport.font_scale;
    let row_entity = entity;
    let selection_groups = rows.clone();
    let row_selection_groups = rows.clone();
    let selection_copy_rows = rows.clone();
    let selection_items = conversation.items.clone();
    let selection_state = list_state.clone();
    transcript_list_grouped(
        list_state.clone(),
        move |index| selection_group_start(&selection_groups, index),
        move |range| copy_transcript_row_range(&selection_items, &selection_copy_rows, range),
        move |index, _, cx| {
            let _timing = crate::app::infrastructure::performance::OperationTiming::new(
                crate::app::infrastructure::performance::OperationKind::TranscriptRow,
                1,
            );
            let Some(row) = rows.get(index).copied() else {
                return div().into_any_element();
            };
            let expanded = resolved_expanded(row, &conversation.items, &disclosure_states);
            let last = index + 1 == rows.len();
            let reserves_tail =
                last && latest_allows_tail_reserve(row, &conversation.items, expanded);
            let column = viewport.column.transcript();
            #[cfg(test)]
            let column = column.debug_selector(move || format!("transcript-row-{index}"));
            let content = column
                .text_size(theme().type_scale.body * font_scale)
                .line_height(theme().type_scale.line_body * font_scale)
                .when(reserves_tail, |row| row.pb(viewport.tail_reserve))
                .child(
                    div()
                        .w_full()
                        .when(
                            selection_state.selection_contains(selection_group_start(
                                &row_selection_groups,
                                index,
                            )),
                            |row| row.bg(theme().colors.highlight),
                        )
                        .child(div().w_full().child(render_row(
                            font_scale,
                            row,
                            &conversation.items,
                            expanded,
                            &disclosure_states,
                            file_trees.get(&row.disclosure_key()),
                            &markdown_cache,
                            row_entity.clone(),
                            cx,
                        ))),
                )
                .when(last && viewport.show_working, |column| {
                    column.child(working_status(font_scale))
                })
                .into_any_element();
            transcript_context_menu(
                index,
                row,
                conversation.items.clone(),
                selection_state.clone(),
                row_entity.clone(),
                expanded,
                content,
            )
        },
        viewport,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render(
    list_state: &TranscriptListState,
    viewport: TranscriptViewport,
    rows: std::sync::Arc<PersistentVec<TranscriptRow>>,
    conversation: Arc<crate::reviews::presentation::TranscriptPresentation>,
    disclosure_states: std::collections::HashMap<usize, bool>,
    file_trees: std::collections::HashMap<usize, crate::app::ui::change_tree::ChangeTreeState>,
    markdown_cache: TranscriptMarkdownCache,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    if rows.is_empty() {
        return div()
            .size_full()
            .bg(theme().colors.canvas)
            .when(viewport.show_working, |root| {
                root.child(
                    viewport
                        .column
                        .transcript()
                        .child(working_status(viewport.font_scale)),
                )
            })
            .into_any_element();
    }

    let history_tail = list_state.is_history_tail();
    let visual_selection_active = list_state.selected_text().is_some();
    let jump = entity.clone();
    let view = build_list(
        list_state,
        viewport.clone(),
        rows,
        conversation,
        disclosure_states,
        file_trees,
        markdown_cache,
        entity,
    );
    div()
        .id(if history_tail {
            "history-tail"
        } else {
            "transcript-document"
        })
        .when(history_tail, |root| {
            root.capture_key_down(|event, window, cx| {
                if crate::app::ui::primitives::activates_button(event) {
                    window.prevent_default();
                    cx.stop_propagation();
                }
            })
        })
        .relative()
        .size_full()
        .when(visual_selection_active, |root| {
            root.key_context(list::TRANSCRIPT_SELECTION_KEY_CONTEXT)
        })
        .flex()
        .flex_col()
        .child(
            div()
                .flex_1()
                .min_h_0()
                .overflow_y_hidden()
                .flex()
                .bg(theme().colors.canvas)
                .child(view),
        )
        .when(!history_tail && !viewport.following, |root| {
            root.child(
                div()
                    .absolute()
                    .bottom(theme().space.xs)
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(div().block_mouse_except_scroll().child(button(
                        "jump-to-latest",
                        if viewport.unseen == 0 {
                            "Jump to latest".to_owned()
                        } else {
                            format!("Jump to latest · {} new", viewport.unseen)
                        },
                        ButtonTone::Accent,
                        true,
                        move |_, cx| {
                            let _ = jump.update(cx, |this, cx| this.jump_to_latest(cx));
                        },
                    ))),
            )
        })
        .into_any_element()
}

fn transcript_context_menu(
    row_index: usize,
    row: TranscriptRow,
    items: PersistentVec<Arc<TranscriptItem>>,
    selection_state: TranscriptListState,
    entity: WeakEntity<FarcasterApp>,
    expanded: bool,
    content: AnyElement,
) -> AnyElement {
    ContextMenuTrigger::new(format!("transcript-context-trigger-{row_index}"), content)
        .context_menu(move |menu, window, cx| {
            let selected_text = selection_state.copy_selection_text(window, cx);
            let mut menu = menu.min_w(theme().size(190.0));
            if let Some(text) = selected_text {
                let text = gpui::SharedString::from(text);
                let quote = entity.clone();
                let excerpt = text.clone();
                let run = entity.clone();
                let command = text.clone();
                menu = menu
                    .item(
                        PopupMenuItem::new("Copy")
                            .action(Box::new(CopySelection))
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
                            }),
                    )
                    .item(PopupMenuItem::new("Quote in reply")
                        .action(Box::new(AddSelectionToChat))
                        .on_click(move |_, window, cx| {
                            let _ = quote.update(cx, |app, cx| app.quote_in_reply(&excerpt, window, cx));
                        }))
                    .item(PopupMenuItem::new("Run selection in terminal…").on_click(move |_, window, cx| {
                        let _ = run.update(cx, |app, cx| {
                            app.review_terminal_command(command.clone(), window, cx)
                        });
                    }))
                    .separator();
            }

            if let TranscriptRow::Review { index, .. } = row
                && let Some(artifact) = review_artifact::from_item(&items[index])
            {
                let entity = entity.clone();
                menu = menu.item(PopupMenuItem::new("Open review").on_click(
                    move |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.open_review_editor(
                                artifact.project.clone(),
                                artifact.review.clone(),
                                window,
                                cx,
                            );
                        });
                    },
                ));
            }

            if matches!(row, TranscriptRow::ActivityGroup { .. } | TranscriptRow::Review { .. })
                    || matches!(row, TranscriptRow::Item { index, .. } if items[index].kind == TranscriptKind::Tool)
            {
                let entity = entity.clone();
                menu = menu.item(PopupMenuItem::new(if matches!(row, TranscriptRow::Review { .. }) {
                    if expanded { "Hide locations" } else { "Show locations" }
                } else if expanded {
                    "Hide activity details"
                } else {
                    "Show activity details"
                }).on_click(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.set_transcript_item_expanded(row.disclosure_key(), !expanded, cx);
                    });
                })).separator();
                let commands = items.iter_range(row.item_start()..row.item_end())
                    .filter_map(|item| item.tool_details.as_ref()?.command_preview())
                    .collect::<Vec<_>>();
                if !commands.is_empty() {
                    let label = if commands.len() == 1 { "Copy full invocation" } else { "Copy full invocations" };
                    let commands = commands.join("\n\n");
                    menu = menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(commands.clone()));
                    }));
                }
                let raw = items.iter_range(row.item_start()..row.item_end())
                    .filter_map(|item| item.tool_details.as_ref().map(|details| details.inspection_text()))
                    .collect::<Vec<_>>().join("\n\n");
                if !raw.is_empty() {
                    menu = menu.item(PopupMenuItem::new("Copy raw tool input/output").on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                    })).separator();
                }
            }

            let row_text = copy_transcript_items(&items, row.item_start()..=row.item_end() - 1);
            let all_text =
                (!items.is_empty()).then(|| copy_transcript_items(&items, 0..=items.len() - 1));
            let entity = entity.clone();
            menu.item(
                PopupMenuItem::new(if matches!(row, TranscriptRow::ActivityGroup { .. }) {
                    "Copy tool group"
                } else {
                    "Copy entire message"
                })
                .disabled(row_text.trim().is_empty())
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(row_text.clone()));
                }),
            )
            .item(
                PopupMenuItem::new("Copy entire transcript")
                    .disabled(all_text.is_none())
                    .on_click(move |_, _, cx| {
                        if let Some(text) = &all_text {
                            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        }
                    }),
            )
            .item(
                PopupMenuItem::new("Open transcript in Neovim")
                    .action(Box::new(crate::app::OpenTranscriptScratch))
                    .on_click(move |_, window, cx| {
                        let _ = entity.update(cx, |this, cx| {
                            this.open_transcript_scratch(window, cx);
                        });
                    }),
            )
        })
        .into_any_element()
}

pub(super) fn latest_allows_tail_reserve(
    row: TranscriptRow,
    items: &PersistentVec<Arc<TranscriptItem>>,
    expanded: bool,
) -> bool {
    match row {
        TranscriptRow::MessageChunk { .. } | TranscriptRow::StreamChunk { .. } => true,
        TranscriptRow::Item { index, .. } => {
            !expanded
                || !matches!(
                    items[index].kind,
                    TranscriptKind::Thinking | TranscriptKind::Error | TranscriptKind::AgentResult
                )
        }
        TranscriptRow::ActivityGroup { .. } | TranscriptRow::Review { .. } => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn render_row(
    font_scale: f32,
    row: TranscriptRow,
    items: &PersistentVec<Arc<TranscriptItem>>,
    expanded: bool,
    disclosure_states: &std::collections::HashMap<usize, bool>,
    file_tree: Option<&crate::app::ui::change_tree::ChangeTreeState>,
    markdown_cache: &TranscriptMarkdownCache,
    entity: WeakEntity<FarcasterApp>,
    cx: &mut gpui::App,
) -> AnyElement {
    let key = row.key();
    match row {
        TranscriptRow::Review { index, working, .. } => review_artifact::from_item(&items[index])
            .map_or_else(
                || div().into_any_element(),
                |artifact| review::render(font_scale, key, artifact, expanded, working, entity),
            ),
        TranscriptRow::ActivityGroup { start, len, .. } => render_activity_group(
            font_scale,
            row.disclosure_key(),
            items,
            start,
            len,
            expanded,
            disclosure_states,
            file_tree,
            entity,
            cx,
        ),
        TranscriptRow::MessageChunk {
            index,
            start,
            end,
            block,
            revision,
            fence,
            ..
        } => render_message(
            font_scale,
            row,
            items,
            Some(markdown_cache.state_with(
                MarkdownStateKey::message_chunk(index, block, revision),
                || {
                    markdown_cache.chunk_text(
                        index,
                        &items[index].text,
                        MarkdownChunk { start, end, fence },
                    )
                },
                items[index].kind == TranscriptKind::User,
                cx,
            )),
            None,
            entity,
            cx,
        ),
        TranscriptRow::StreamChunk {
            index,
            chunk,
            revision,
            ..
        } => {
            let item = &items[index];
            let state = match item.stream_chunks.get(chunk) {
                Some(text) => markdown_cache.state(
                    MarkdownStateKey::stream_chunk(index, chunk, revision),
                    text,
                    false,
                    cx,
                ),
                None => markdown_cache.live_stream_state(index, chunk, revision, &item.text, cx),
            };
            render_message(font_scale, row, items, Some(state), None, entity, cx)
        }
        TranscriptRow::Item { index, .. }
            if matches!(items[index].kind, TranscriptKind::Compaction(_)) =>
        {
            detail_rows::render_compaction(font_scale, key, &items[index])
        }
        TranscriptRow::Item { index, .. } if items[index].kind == TranscriptKind::Error => {
            render_error(font_scale, key, &items[index], expanded, entity)
        }
        TranscriptRow::Item { index, revision }
            if items[index].invocation.as_ref().is_some_and(|resolved| {
                is_mixed_invocation_message(&items[index].text, resolved)
            }) =>
        {
            let resolved = message_rows::invocation_resolution(&items[index]);
            let markdown = highlighted_invocation_markdown(&items[index].text, resolved);
            render_message(
                font_scale,
                row,
                items,
                Some(markdown_cache.state(
                    MarkdownStateKey::item(index, revision),
                    &markdown,
                    items[index].kind == TranscriptKind::User,
                    cx,
                )),
                Some(invocation_transcript_markdown_style(resolved)),
                entity,
                cx,
            )
        }
        TranscriptRow::Item { index, .. } if items[index].invocation.is_some() => {
            render_invocation(font_scale, key, &items[index], entity)
        }
        TranscriptRow::Item { index, .. } if items[index].kind == TranscriptKind::Tool => {
            render_tool(font_scale, key, &items[index], expanded, entity, cx)
        }
        TranscriptRow::Item { index, revision }
            if matches!(
                items[index].kind,
                TranscriptKind::AgentResult | TranscriptKind::PeerMessage
            ) =>
        {
            let markdown_state = expanded.then(|| {
                markdown_cache.state(
                    MarkdownStateKey::item(index, revision),
                    &items[index].text,
                    false,
                    cx,
                )
            });
            render_agent_message(
                font_scale,
                key,
                &items[index],
                expanded,
                markdown_state,
                entity,
            )
        }
        TranscriptRow::Item { index, .. } if items[index].kind == TranscriptKind::Thinking => {
            render_thinking(font_scale, key, &items[index], expanded, entity)
        }
        TranscriptRow::Item { index, revision } => {
            let markdown_state = matches!(
                items[index].kind,
                TranscriptKind::User | TranscriptKind::Assistant
            )
            .then(|| {
                markdown_cache.state(
                    MarkdownStateKey::item(index, revision),
                    &items[index].text,
                    items[index].kind == TranscriptKind::User,
                    cx,
                )
            });
            render_message(font_scale, row, items, markdown_state, None, entity, cx)
        }
    }
}

fn transcript_title_row(
    id: impl Into<gpui::ElementId>,
    expanded: bool,
    expandable: bool,
    label: String,
    key: usize,
    entity: WeakEntity<FarcasterApp>,
) -> Stateful<Div> {
    disclosure_title_row(
        id,
        expanded,
        expandable,
        label,
        toggle_transcript_item(entity, key, expanded),
    )
}

fn toggle_transcript_item(
    entity: WeakEntity<FarcasterApp>,
    key: usize,
    expanded: bool,
) -> impl Fn(&mut gpui::Window, &mut gpui::App) + 'static {
    move |_, cx| {
        let _ = entity.update(cx, |this, cx| {
            this.set_transcript_item_expanded(key, !expanded, cx)
        });
    }
}

fn selectable_text(
    font_scale: f32,
    id: impl Into<gpui::ElementId>,
    text: impl Into<gpui::SharedString>,
) -> TextView {
    let text = text.into();
    styled_selectable_text(
        font_scale,
        TextView::markdown(id, super::markdown::clickable_images(&text).into_owned()),
    )
}

fn selectable_text_state(font_scale: f32, state: &Entity<TextViewState>) -> TextView {
    styled_selectable_text(font_scale, TextView::new(state))
}

fn styled_selectable_text(font_scale: f32, text: TextView) -> TextView {
    let style = scaled_markdown_style(transcript_markdown_style(), font_scale);
    text.style(style)
        .code_block_actions(|block, _, _| copy_code::CopyCodeButton::new(block.code()))
        .selectable(true)
        .w_full()
        .min_w_0()
        .text_size(theme().type_scale.reading * font_scale)
        .line_height(theme().type_scale.line_reading * font_scale)
}

fn technical_text(
    font_scale: f32,
    id: impl Into<gpui::ElementId>,
    text: impl Into<gpui::SharedString>,
) -> TextView {
    selectable_text(font_scale, id, text)
        .font_family(MONO_FONT_FAMILY)
        .text_size(theme().type_scale.body_small * font_scale)
        .line_height(theme().type_scale.line_code * font_scale)
}

fn scaled_markdown_style(mut style: TextViewStyle, font_scale: f32) -> TextViewStyle {
    style.heading_base_font_size = theme().type_scale.reading * font_scale;
    style.code_block.text.font_size = Some((theme().type_scale.body_small * font_scale).into());
    style.code_block.text.line_height = Some((theme().type_scale.line_code * font_scale).into());
    style
}

pub(super) fn transcript_markdown_style() -> TextViewStyle {
    transcript_markdown_style_with_inline_code(HighlightStyle {
        color: Some(theme().colors.code.into()),
        background_color: Some(theme().colors.panel.into()),
        font_weight: Some(FontWeight::NORMAL),
        ..HighlightStyle::default()
    })
}

pub(super) fn invocation_transcript_markdown_style(resolved: &str) -> TextViewStyle {
    let skill = message_rows::resolved_contains_skill(resolved);
    transcript_markdown_style_with_inline_code(HighlightStyle {
        color: Some(
            if skill {
                theme().colors.skill
            } else {
                theme().colors.accent
            }
            .into(),
        ),
        background_color: if skill {
            None
        } else {
            Some(theme().colors.panel.into())
        },
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    })
}

fn transcript_markdown_style_with_inline_code(inline_code: HighlightStyle) -> TextViewStyle {
    let mut code_block = StyleRefinement::default();
    code_block.padding.right = Some((theme().controls.icon_button + theme().size(16.0)).into());
    code_block.overflow.x = Some(Overflow::Scroll);
    code_block.restrict_scroll_to_axis = Some(true);
    TextViewStyle {
        paragraph_gap: rems(0.75),
        heading_base_font_size: theme().type_scale.reading,
        highlight_theme: highlight_theme(),
        code_block,
        inline_code,
        is_dark: appearance() == Appearance::Dark,
        ..TextViewStyle::default()
    }
}

fn fenced_text(text: &str) -> String {
    if text.is_empty() {
        return "No output".into();
    }
    format!("```text\n{}\n```", text.replace("```", "``\\`"))
}

fn item_color(item: &TranscriptItem) -> gpui::Rgba {
    match item.kind {
        TranscriptKind::Error => theme().colors.error,
        TranscriptKind::Notice
        | TranscriptKind::Custom
        | TranscriptKind::AgentResult
        | TranscriptKind::Compaction(_) => theme().colors.muted,
        TranscriptKind::User | TranscriptKind::Assistant | TranscriptKind::PeerMessage => {
            theme().colors.text
        }
        TranscriptKind::Thinking | TranscriptKind::Tool => theme().colors.subtle,
    }
}
