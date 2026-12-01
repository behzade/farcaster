use gpui::{
    AnyElement, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, div, px,
};

use crate::app::{SessionScreen, SettingsTab};
use crate::views::{assets::brand_mark, theme::MobileTheme};

pub(crate) fn render_empty_chat(
    theme: &'static MobileTheme,
    screen: WeakEntity<SessionScreen>,
    paired: bool,
    connected: bool,
    connecting: bool,
    selected: bool,
    ready: bool,
    error: Option<&str>,
) -> AnyElement {
    let colors = theme.colors;
    let (title, action) = if !paired {
        ("Pair with another Farcaster device", Some("Open pairing"))
    } else if connecting {
        ("Connecting to the paired device…", None)
    } else if !connected {
        (
            "Paired device unavailable",
            (!selected).then_some("Find machine"),
        )
    } else if selected && !ready && error.is_none() {
        ("Loading history…", None)
    } else if selected && !ready {
        ("Could not load session", None)
    } else if selected {
        ("No messages yet", None)
    } else {
        ("Choose a session", Some("Open sessions"))
    };
    div()
        .id("empty-chat")
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px(px(24.))
        .gap(px(14.))
        .child(brand_mark(46.0))
        .child(
            div()
                .text_center()
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .children(error.filter(|_| !selected).map(|message| {
            div()
                .text_size(px(13.))
                .text_center()
                .text_color(colors.muted)
                .child(message.to_owned())
        }))
        .children(action.map(|label| {
            div()
                .id("empty-session-action")
                .rounded(px(8.))
                .px(px(14.))
                .py(px(9.))
                .bg(colors.panel)
                .text_color(colors.accent)
                .child(label)
                .on_click(move |_, window, cx| {
                    let _ = screen.update(cx, |screen, cx| {
                        if !paired {
                            screen.open_settings(SettingsTab::Connection, window, cx);
                        } else if !connected {
                            screen.open_settings(SettingsTab::Connection, window, cx);
                        } else {
                            screen.open_drawer(window, cx);
                        }
                    });
                })
        }))
        .into_any_element()
}
