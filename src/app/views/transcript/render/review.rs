use std::rc::Rc;

use crate::{
    app::{
        FarcasterApp,
        ui::{
            assets::AppIcon,
            grid,
            primitives::{
                AppIconSize, AppTooltip as _, activates_button, app_icon, icon_control,
                on_press_control,
            },
            theme::theme,
        },
        views::transcript::tool_changes,
    },
    reviews::Review,
};
use gpui::{
    AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, prelude::FluentBuilder as _,
};

use super::review_artifact::Artifact;

#[allow(clippy::too_many_arguments)]
pub(super) fn render(
    font_scale: f32,
    key: usize,
    artifact: Artifact,
    expanded: bool,
    working: bool,
    entity: WeakEntity<FarcasterApp>,
) -> AnyElement {
    use crate::app::ui::{
        file_icons::file_icon,
        theme::{MONO_FONT_FAMILY, UI_FONT_FAMILY},
    };
    let review = artifact.review;
    let project = artifact.project;
    let open_review = review.clone();
    let open_project = project.clone();
    let open_entity = entity.clone();
    div()
        .w_full()
        .px(grid::transcript_inset())
        .py(theme().space.xs)
        .font_family(UI_FONT_FAMILY)
        .text_size(theme().type_scale.body_small * font_scale)
        .flex()
        .flex_col()
        .gap(theme().space.xs)
        .child(review_header(
            key,
            review.title.clone(),
            review.items.len(),
            expanded,
            super::toggle_transcript_item(entity.clone(), key, expanded),
            move |window, cx| {
                let _ = open_entity.update(cx, |this, cx| {
                    this.open_review_editor(open_project.clone(), open_review.clone(), window, cx);
                });
            },
        ))
        .when(working, |row| {
            row.child(
                div()
                    .text_color(theme().colors.muted)
                    .child("Agent still working"),
            )
        })
        .when(expanded, |row| {
            row.child(
                div()
                    .pl(theme().space.sm)
                    .flex()
                    .flex_col()
                    .gap(theme().space.xs)
                    .children(review.items.iter().enumerate().map(|(index, location)| {
                        let line = location
                            .start_line
                            .map_or(String::new(), |line| match location.end_line {
                                Some(end) => format!(":{line}–{end}"),
                                None => format!(":{line}"),
                            });
                        let path = format!("{}{line}", location.path);
                        let single = Review {
                            title: review.title.clone(),
                            items: vec![location.clone()],
                        };
                        let project = project.clone();
                        let entity = entity.clone();
                        tool_changes::title_row(
                            format!("review-location-{key}-{index}"),
                            format!("{path} — {}", location.note),
                            move |window, cx| {
                                let _ = entity.update(cx, |this, cx| {
                                    this.open_review_editor(
                                        project.clone(),
                                        single.clone(),
                                        window,
                                        cx,
                                    );
                                });
                            },
                        )
                        .flex_col()
                        .items_start()
                        .py(theme().space.xs)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(theme().space.xs)
                                .child(file_icon(std::path::Path::new(&location.path)))
                                .child(
                                    div()
                                        .font_family(MONO_FONT_FAMILY)
                                        .text_color(theme().colors.text)
                                        .child(path),
                                ),
                        )
                        .child(
                            div()
                                .pl(theme().icons.inline + theme().space.xs)
                                .text_color(theme().colors.muted)
                                .child(location.note.clone()),
                        )
                    }))
                    .child(div().text_color(theme().colors.muted).child(
                        "Suggested locations, not a verified changeset. Line ranges may be stale.",
                    )),
            )
        })
        .into_any_element()
}

fn review_header(
    key: usize,
    title: String,
    count: usize,
    expanded: bool,
    toggle: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    open: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Div {
    let modifier = if cfg!(target_os = "macos") {
        "Option"
    } else {
        "Alt"
    };
    let action = if expanded { "hide" } else { "show" };
    let label = format!("Open review: {title} · {modifier}-click to {action} locations");
    let (caret, disclosure_label) = if expanded {
        (AppIcon::CaretDown, format!("Hide locations for {title}"))
    } else {
        (AppIcon::CaretRight, format!("Show locations for {title}"))
    };
    let toggle = Rc::new(toggle);
    let click_disclosure = Rc::clone(&toggle);
    let key_disclosure = Rc::clone(&toggle);
    let disclosure = icon_control(("review-disclosure", key), disclosure_label)
        .aria_expanded(expanded)
        .text_color(theme().colors.muted)
        .hover(|button| {
            button
                .bg(theme().colors.highlight)
                .text_color(theme().colors.text)
        })
        .debug_selector(move || format!("review-disclosure-{key}"))
        .child(app_icon(caret, AppIconSize::Inline));
    let disclosure = on_press_control(disclosure, move |window, cx| {
        cx.stop_propagation();
        click_disclosure(window, cx);
    })
    .on_key_down(move |event, window, cx| {
        if activates_button(event) {
            cx.stop_propagation();
            key_disclosure(window, cx);
        }
    });

    grid::row().child(disclosure).child(
        tool_changes::activation_row(
            format!("review-header-{key}"),
            label.clone(),
            move |alt, window, cx| {
                if alt {
                    toggle(window, cx);
                } else {
                    open(window, cx);
                }
            },
        )
        .app_tooltip(label)
        .debug_selector(move || format!("review-header-{key}"))
        .flex_1()
        .gap(theme().space.sm)
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(theme().colors.code)
                .underline()
                .child(title),
        )
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_color(theme().colors.muted)
                .child(format!(
                    "{count} {}",
                    if count == 1 { "location" } else { "locations" }
                )),
        ),
    )
}

#[cfg(test)]
#[path = "review_tests.rs"]
mod tests;
