use crate::app::ui::theme::theme;
use gpui::{
    Div, FontWeight, InteractiveElement as _, ParentElement as _, Role, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};

#[derive(Clone, Copy)]
pub(crate) struct DiffColumns {
    added: gpui::Pixels,
    removed: gpui::Pixels,
}

impl DiffColumns {
    pub(crate) fn for_counts(counts: impl IntoIterator<Item = (usize, usize)>) -> Self {
        let totals = counts
            .into_iter()
            .fold((0usize, 0usize), |(a, r), (added, removed)| {
                (a.saturating_add(added), r.saturating_add(removed))
            });
        let width = |n: usize| theme().size((8.0 * (n.to_string().len() + 1) as f32).max(36.0));
        Self {
            added: width(totals.0),
            removed: width(totals.1),
        }
    }
}

pub(crate) fn folder_change_summary(counts: Option<(usize, usize)>, columns: DiffColumns) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .flex()
        .items_center()
        .gap(theme().space.xs)
        .font_weight(FontWeight::MEDIUM)
        .children(diff_count_columns(counts, true, columns))
}

pub(crate) fn change_group_label(label: String) -> Div {
    div()
        .min_w_0()
        .flex_1()
        .text_size(theme().type_scale.caption)
        .font_weight(FontWeight::NORMAL)
        .text_color(theme().colors.muted)
        .truncate()
        .child(label)
}

pub(crate) fn change_path_prefix(path: &std::path::Path) -> Div {
    div()
        .min_w_0()
        .text_size(theme().type_scale.caption)
        .text_color(theme().colors.muted)
        .truncate()
        .mb(theme().space.xs)
        .child(path.to_string_lossy().into_owned())
}

pub(crate) fn diff_count_columns(
    counts: Option<(usize, usize)>,
    show_zero: bool,
    columns: DiffColumns,
) -> impl Iterator<Item = Div> {
    counts.into_iter().flat_map(move |(added, removed)| {
        let column = |sign: char, count, color, width| {
            div()
                .w(width)
                .flex_none()
                .text_right()
                .text_color(color)
                .when(show_zero || count != 0, |slot| {
                    slot.child(format!("{sign}{count}"))
                })
        };
        let colors = theme().colors;
        [
            column('+', added, colors.success, columns.added)
                .debug_selector(|| "diff-added-column".into()),
            column('−', removed, colors.error, columns.removed)
                .debug_selector(|| "diff-removed-column".into()),
        ]
    })
}

pub(crate) fn section_heading(title: impl Into<SharedString>) -> impl gpui::IntoElement {
    let title = title.into();
    div()
        .id(title.clone())
        .role(Role::Heading)
        .aria_label(title.clone())
        .aria_level(2)
        .text_size(theme().type_scale.reading)
        .line_height(theme().type_scale.line_reading)
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme().colors.text)
        .child(title)
}
