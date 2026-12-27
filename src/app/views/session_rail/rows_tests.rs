use super::*;
use gpui::{point, px, size};

#[gpui::test]
fn titles_get_the_full_first_line_in_both_views(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let cx = cx.add_empty_window();
    for width in [220.0, 280.0, 400.0] {
        for grouped in [false, true] {
            cx.draw(
                point(px(0.0), px(0.0)),
                size(px(width), px(100.0)),
                |_, _| {
                    div()
                        .w(px(width))
                        .h(session_row_height())
                        .flex()
                        .child(session_row_content(
                            &RowLayout {
                                grouped,
                                ..Default::default()
                            },
                            false,
                            session_title(
                                "A long session title that needs the available width ".repeat(3),
                                false,
                                false,
                                false,
                            )
                            .debug_selector(|| "title".into())
                            .into_any_element(),
                            None,
                            div()
                                .debug_selector(|| "project".into())
                                .min_w_0()
                                .h(px(20.0))
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .child("A project name too long for the row")
                                .into_any_element(),
                            div()
                                .debug_selector(|| "actions".into())
                                .flex_none()
                                .w(px(100.0))
                                .h(theme().controls.icon_button)
                                .into_any_element(),
                        ))
                },
            );
            let title = cx.debug_bounds("title").expect("title");
            let actions = cx.debug_bounds("actions").expect("actions");
            assert!(title.size.height <= theme().type_scale.line_body);
            assert!(title.size.width > px(0.0));
            assert!(actions.right() <= px(width));
            assert!(actions.bottom() <= session_row_height());
            let project = cx.debug_bounds("project").expect("metadata");
            assert!(project.right() <= actions.left());
            assert!(title.bottom() <= actions.top());
            assert_eq!(title.left(), project.left());
            assert_eq!(title.right(), px(width));
            assert!(title.right() > actions.left());
        }
    }
}

#[gpui::test]
fn age_fits_beside_project_or_drops_out_as_a_unit(cx: &mut gpui::TestAppContext) {
    cx.update(gpui_component::init);
    let cx = cx.add_empty_window();
    for width in [110., 240.] {
        cx.draw(point(px(0.), px(0.)), size(px(width), px(100.)), |_, _| {
            div().w(px(width)).child(project_metadata(
                Some(
                    div()
                        .debug_selector(|| "project".into())
                        .w(px(100.))
                        .child("project")
                        .into_any_element(),
                ),
                "12d".into(),
            ))
        });
        let metadata = cx.debug_bounds("session-metadata").expect("metadata");
        let project = cx.debug_bounds("project").expect("project");
        let age = cx.debug_bounds("session-age").expect("age");
        assert_eq!(project.size.width, px(100.));
        if width == 110. {
            assert!(age.top() >= metadata.bottom(), "{age:?} in {metadata:?}");
        } else {
            assert!(age.left() >= project.right());
            assert!(age.right() <= metadata.right());
            assert_eq!(age.top(), metadata.top());
        }
    }
}
