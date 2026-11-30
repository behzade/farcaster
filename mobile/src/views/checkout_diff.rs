use std::sync::Arc;

use gpui::{
    IntoElement, ListHorizontalSizingBehavior, ParentElement as _, SharedString, Styled as _, div,
    px, uniform_list,
};

use super::{assets::MONO_FONT_FAMILY, theme::Colors};

pub(crate) struct CheckoutDiff {
    lines: Vec<SharedString>,
    widest: Option<usize>,
}

impl CheckoutDiff {
    pub(crate) fn new(patch: &str) -> Self {
        let lines: Vec<SharedString> = patch
            .lines()
            .map(|line| line.replace('\t', "    ").into())
            .collect();
        let widest = lines
            .iter()
            .enumerate()
            .max_by_key(|(_, line)| line.chars().count())
            .map(|(i, _)| i);
        Self { lines, widest }
    }

    pub(crate) fn render(self: &Arc<Self>, colors: Colors) -> impl IntoElement {
        let patch = self.clone();
        uniform_list(
            "checkout-diff-lines",
            self.lines.len(),
            move |range, _, _| {
                range
                    .map(|i| {
                        let line = &patch.lines[i];
                        let color = match line.as_bytes().first() {
                            Some(b'+') => colors.success,
                            Some(b'-') => colors.error,
                            Some(b'@') => colors.link,
                            _ => colors.text,
                        };
                        div()
                            .h(px(20.))
                            .line_height(px(20.))
                            .whitespace_nowrap()
                            .font_family(MONO_FONT_FAMILY)
                            .text_size(px(12.))
                            .text_color(color)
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
