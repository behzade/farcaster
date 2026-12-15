use gpui::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _,
};

use crate::{
    app::{
        AppSurface, FarcasterApp,
        ui::{
            assets::AppIcon,
            navigation::{Command, command_key},
            primitives::{AppIconSize, AppTooltip as _, app_icon, icon_control, on_button_press},
            theme::theme,
        },
    },
    storage::EditorChoice,
};

pub(super) type SurfaceAction = fn(&mut FarcasterApp, &mut Window, &mut Context<FarcasterApp>);

impl FarcasterApp {
    pub(super) fn workspace_identity(
        &self,
        editor: EditorChoice,
        compact: bool,
    ) -> impl IntoElement {
        let t = theme();
        let (harness, title) = self
            .sidebar_catalog_row(&self.sessions.all)
            .map(|session| (AppIcon::for_harness(session.harness), session.title.clone()))
            .or_else(|| {
                let selected = self.sessions.selected_draft.as_deref()?;
                self.sessions
                    .drafts
                    .iter()
                    .find(|draft| draft.id == selected)
                    .map(|draft| {
                        let target = crate::sessions::draft_target(selected);
                        let text = self.composer.sessions.text_for(&target);
                        (
                            AppIcon::for_harness(draft.harness),
                            crate::app::views::session_rail::draft_title(draft, text),
                        )
                    })
            })
            .unwrap_or_else(|| (AppIcon::Code, "New session".into()));
        let icon = match self.workspace.surface {
            AppSurface::Editor => AppIcon::for_editor(editor),
            AppSurface::Terminal => AppIcon::Ghostty,
            AppSurface::Chat | AppSurface::Work => harness,
        };
        div()
            .debug_selector(|| "workspace-identity".into())
            .flex()
            .items_center()
            .gap(t.space.sm)
            .min_w_0()
            .when(!compact, |row| {
                row.child(app_icon(icon, AppIconSize::Control).text_color(t.colors.muted))
            })
            .child(
                div()
                    .debug_selector(|| "workspace-session-title".into())
                    .min_w_0()
                    .text_ellipsis()
                    .text_size(if compact {
                        t.type_scale.body
                    } else {
                        t.size(14.)
                    })
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(t.colors.text)
                    .app_tooltip(title.clone())
                    .child(title),
            )
    }

    pub(super) fn render_surface_switcher(
        &self,
        entity: WeakEntity<Self>,
        editor: EditorChoice,
        compact: bool,
    ) -> impl IntoElement {
        let t = theme();
        let (modifier, chat_hint) = if cfg!(target_os = "macos") {
            (
                "Cmd",
                "Chat composer (Cmd+G in app views; Ctrl+G Ctrl+G anywhere)",
            )
        } else {
            ("Ctrl", "Chat composer (Ctrl+G Ctrl+G anywhere)")
        };
        let tab = |surface,
                   id: &'static str,
                   caption: &'static str,
                   label: String,
                   icon,
                   action: SurfaceAction| {
            let entity = entity.clone();
            let active = self.workspace.surface == surface;
            on_button_press(
                icon_control(id, label)
                    .role(gpui::Role::Tab)
                    .debug_selector(move || id.into())
                    .aria_selected(active)
                    .relative()
                    .h_full()
                    .rounded_none()
                    .text_color(t.colors.muted)
                    .hover(|control| control.bg(t.colors.highlight).text_color(t.colors.text))
                    .when(active, |tab| {
                        tab.text_color(if compact {
                            t.colors.accent
                        } else {
                            t.colors.text
                        })
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left(t.space.xs)
                                .right(t.space.xs)
                                .h(t.size(2.))
                                .bg(t.colors.accent),
                        )
                    })
                    .map(|tab| {
                        if compact {
                            tab.child(app_icon(icon, AppIconSize::Control))
                        } else {
                            tab.w_auto()
                                .px(t.size(10.))
                                .text_size(t.type_scale.body)
                                .child(caption)
                        }
                    }),
                move |window, cx| {
                    let _ = entity.update(cx, |app, cx| action(app, window, cx));
                },
            )
        };
        div()
            .id("workspace-surface-tabs")
            .role(gpui::Role::TabList)
            .aria_label("Workspace views")
            .h_full()
            .flex()
            .items_center()
            .gap(t.size(2.))
            .child(tab(
                AppSurface::Chat,
                "show-chat-surface",
                "Chat",
                chat_hint.into(),
                AppIcon::ChatCircleDots,
                Self::show_chat_surface,
            ))
            .child(tab(
                AppSurface::Editor,
                "show-editor-surface",
                "Editor",
                format!(
                    "{} ({modifier}+E in app views; {} anywhere)",
                    editor.label(),
                    command_key(Command::Editor)
                ),
                AppIcon::Code,
                Self::show_editor_surface,
            ))
            .child(tab(
                AppSurface::Terminal,
                "show-terminal-surface",
                "Terminal",
                format!(
                    "Terminal ({modifier}+T in app views; {} anywhere)",
                    command_key(Command::Terminal)
                ),
                AppIcon::TerminalWindow,
                Self::show_terminal_surface,
            ))
    }
}
