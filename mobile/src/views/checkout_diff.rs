use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    FontWeight, IntoElement, ListHorizontalSizingBehavior, ParentElement as _, SharedString,
    Styled as _, div, px, uniform_list,
};

use super::{assets::MONO_FONT_FAMILY, theme::Colors};

pub(crate) struct CheckoutDiff {
    lines: Vec<(SharedString, LineKind)>,
    widest: Option<usize>,
}

#[derive(Clone, Copy)]
enum LineKind {
    FileHeader,
    Hunk,
    Added,
    Removed,
    Context,
}

impl CheckoutDiff {
    pub(crate) fn new(patch: &str) -> Self {
        let mut in_hunk = false;
        let lines: Vec<_> = patch
            .lines()
            .map(|line| {
                let kind = if line.starts_with("diff ") {
                    in_hunk = false;
                    LineKind::FileHeader
                } else if line.starts_with("@@") {
                    in_hunk = true;
                    LineKind::Hunk
                } else if !in_hunk && (line.starts_with("+++ ") || line.starts_with("--- ")) {
                    LineKind::FileHeader
                } else if line.starts_with('+') {
                    LineKind::Added
                } else if line.starts_with('-') {
                    LineKind::Removed
                } else {
                    LineKind::Context
                };
                (SharedString::from(line.replace('\t', "    ")), kind)
            })
            .collect();
        let widest = lines
            .iter()
            .enumerate()
            .max_by_key(|(_, (line, _))| line.chars().count())
            .map(|(i, _)| i);
        Self { lines, widest }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub(crate) fn render(self: &Arc<Self>, colors: Colors) -> impl IntoElement {
        let patch = self.clone();
        uniform_list(
            "checkout-diff-lines",
            self.lines.len(),
            move |range, _, _| {
                range
                    .map(|i| {
                        let (line, kind) = &patch.lines[i];
                        let (color, background) = match kind {
                            LineKind::FileHeader => (colors.muted, None),
                            LineKind::Hunk => (colors.link, Some(colors.surface)),
                            LineKind::Added => (colors.success, Some(colors.success.alpha(0.10))),
                            LineKind::Removed => (colors.error, Some(colors.error.alpha(0.10))),
                            LineKind::Context => (colors.text, None),
                        };
                        div()
                            .min_w_full()
                            .h(px(21.))
                            .line_height(px(21.))
                            .px(px(12.))
                            .whitespace_nowrap()
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(px(12.))
                            .text_color(color)
                            .when(matches!(kind, LineKind::Hunk), |row| {
                                row.font_weight(FontWeight::MEDIUM)
                            })
                            .when_some(background, |row, background| row.bg(background))
                            .child(line.clone())
                    })
                    .collect()
            },
        )
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .with_width_from_item(self.widest)
        .size_full()
    }
}
