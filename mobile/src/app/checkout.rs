use std::{sync::Arc, time::Duration};

use super::{Overlay, SessionScreen, remote::request};
use crate::views::{
    assets::{MONO_FONT_FAMILY, MobileIcon, icon},
    checkout_diff::CheckoutDiff,
    header::git_branch_icon,
    theme::Colors,
};
use farcaster_pairing::sessions::{
    CHECKOUT_PAGE_SIZE, CheckoutFile, CheckoutPage, CheckoutQuery, RemoteRequest as Request,
    RemoteResponse as Response,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    Animation, AnimationExt as _, AnyElement, BackGesturePhase, Context, Div, Edges, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Rgba, Role, Stateful,
    StatefulInteractiveElement as _, Styled as _, Task, Transformation, Window, div, percentage,
    px, svg,
};

#[derive(Default)]
pub(super) struct Checkout {
    task: Option<Task<()>>,
    page: Option<CheckoutPage>,
    offset: usize,
    file: Option<CheckoutFile>,
    patch: Option<Arc<CheckoutDiff>>,
    error: Option<String>,
}

fn unavailable(result: Result<Response, farcaster_pairing::Error>) -> String {
    match result {
        Ok(Response::Rejected(error)) if error == "Invalid request." => {
            "Update Farcaster on the desktop to view changes.".into()
        }
        Ok(Response::Rejected(error)) => error,
        _ => "Could not load changes from the desktop.".into(),
    }
}

impl SessionScreen {
    pub(super) fn checkout_file_count(&self) -> Option<usize> {
        self.remote
            .checkout
            .page
            .as_ref()
            .map(|page| page.file_count)
    }

    pub(super) fn checkout_label(&self) -> String {
        let state = &self.remote.checkout;
        if let Some(page) = &state.page {
            let count = match page.file_count {
                0 => "No changes".into(),
                1 => "1 changed file".into(),
                n => format!("{n} changed files"),
            };
            format!("{} · {count}", page.branch)
        } else {
            "Repository changes".into()
        }
    }

    pub(crate) fn open_checkout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_keyboard(window, cx);
        self.overlay = Overlay::Checkout;
        #[cfg(target_os = "android")]
        crate::platform::android::set_checkout_back(true);
        self.refresh_checkout(0, cx);
        cx.notify();
    }

    pub(crate) fn checkout_back(&mut self, cx: &mut Context<Self>) {
        match self.overlay {
            Overlay::CheckoutDiff => {
                self.overlay = Overlay::Checkout;
                self.refresh_checkout(self.remote.checkout.offset, cx);
            }
            Overlay::Checkout => {
                self.overlay = Overlay::None;
                #[cfg(target_os = "android")]
                crate::platform::android::set_checkout_back(false);
            }
            _ => return,
        }
        cx.notify();
    }

    pub(super) fn refresh_checkout(&mut self, offset: usize, cx: &mut Context<Self>) {
        let state = &mut self.remote.checkout;
        state.offset = offset;
        state.file = None;
        state.patch = None;
        state.error = None;
        let (Some(client), Some(session)) =
            (self.remote.client.clone(), self.remote.selected.as_ref())
        else {
            return;
        };
        if !session.can_edit() {
            return;
        }
        let selected = session.id;
        let session = session.submission_target();
        self.remote.checkout.task = Some(cx.spawn(async move |weak, cx| {
            let mut offset = offset;
            loop {
                let result = request(
                    client.clone(),
                    Request::Checkout {
                        session,
                        query: CheckoutQuery::Files { offset },
                    },
                )
                .await;
                let next_offset = weak
                    .update(cx, |this, cx| {
                        if this.remote_selected_key() != Some(selected) {
                            return None;
                        }
                        let state = &mut this.remote.checkout;
                        match result {
                            Ok(Response::CheckoutFiles(page)) => {
                                state.offset = page.offset;
                                state.page = Some(page);
                                state.error = None;
                            }
                            other => {
                                state.page = None;
                                state.error = Some(unavailable(other));
                            }
                        }
                        cx.notify();
                        state.page.as_ref().map(|page| page.offset)
                    })
                    .ok()
                    .flatten();
                let Some(next_offset) = next_offset else {
                    break;
                };
                offset = next_offset;
                cx.background_executor()
                    .timer(Duration::from_secs(30))
                    .await;
            }
        }));
        cx.notify();
    }

    fn open_checkout_diff(&mut self, file: CheckoutFile, cx: &mut Context<Self>) {
        let (Some(client), Some(session)) =
            (self.remote.client.clone(), self.remote.selected.as_ref())
        else {
            return;
        };
        let selected = session.id;
        let session = session.submission_target();
        let key = file.key;
        self.overlay = Overlay::CheckoutDiff;
        let state = &mut self.remote.checkout;
        state.file = Some(file);
        state.patch = None;
        state.error = None;
        state.task = Some(cx.spawn(async move |weak, cx| {
            let result = request(
                client,
                Request::Checkout {
                    session,
                    query: CheckoutQuery::Diff { key },
                },
            )
            .await;
            let _ = weak.update(cx, |this, cx| {
                if this.remote_selected_key() != Some(selected)
                    || this.remote.checkout.file.as_ref().map(|file| file.key) != Some(key)
                {
                    return;
                }
                match result {
                    Ok(Response::CheckoutDiff {
                        mut patch,
                        truncated,
                    }) => {
                        if truncated {
                            patch.push_str("\n… Diff preview truncated.");
                        }
                        this.remote.checkout.patch = Some(Arc::new(CheckoutDiff::new(&patch)));
                    }
                    other => this.remote.checkout.error = Some(unavailable(other)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn retry_checkout(&mut self, cx: &mut Context<Self>) {
        if !self.remote.connected() {
            self.connect_paired(cx);
        } else if let Some(file) = self.remote.checkout.file.clone() {
            self.open_checkout_diff(file, cx);
        } else {
            self.refresh_checkout(self.remote.checkout.offset, cx);
        }
    }

    pub(super) fn render_checkout(&self, insets: Edges<Pixels>, cx: &Context<Self>) -> AnyElement {
        let colors = self.theme.colors;
        let diff = self.overlay == Overlay::CheckoutDiff;
        div()
            .id("checkout-screen")
            .absolute()
            .inset_0()
            .occlude()
            .bg(colors.canvas)
            .pt(insets.top)
            .pb(insets.bottom)
            .pl(insets.left)
            .pr(insets.right)
            .flex()
            .flex_col()
            .on_back_gesture(
                cx.listener(|this, event: &gpui::BackGestureEvent, window, cx| {
                    if event.phase == BackGesturePhase::Committed {
                        this.close_overlays(window, cx)
                    }
                }),
            )
            .child(
                div()
                    .flex_none()
                    .min_h(px(52.))
                    .px(px(8.))
                    .bg(colors.composer)
                    .border_b_1()
                    .border_color(colors.border.alpha(0.35))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("checkout-back")
                            .min_h(px(44.))
                            .px(px(10.))
                            .rounded(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .text_color(colors.text)
                            .role(Role::Button)
                            .aria_label(if diff {
                                "Back to changes"
                            } else {
                                "Back to chat"
                            })
                            .active(|button| button.bg(colors.highlight))
                            .child(
                                svg()
                                    .data(include_bytes!(
                                        "../../../assets/phosphor-icons/arrow-left.svg"
                                    ))
                                    .size(px(17.))
                                    .text_color(colors.text),
                            )
                            .child(if diff { "Changes" } else { "Chat" })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
                            ),
                    )
                    .when(!diff, |bar| {
                        bar.child(
                            div()
                                .id("checkout-refresh")
                                .size(px(44.))
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .role(Role::Button)
                                .aria_label("Refresh changes")
                                .active(|button| button.bg(colors.highlight))
                                .child(
                                    svg()
                                        .data(include_bytes!(
                                            "../../../assets/phosphor-icons/arrow-clockwise.svg"
                                        ))
                                        .size(px(17.))
                                        .text_color(colors.text),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.retry_checkout(cx))),
                        )
                    }),
            )
            .children(self.render_checkout_subheader(diff))
            .child(self.render_checkout_body(diff, cx))
            .into_any_element()
    }

    fn render_checkout_subheader(&self, diff: bool) -> Option<Div> {
        let colors = self.theme.colors;
        let state = &self.remote.checkout;
        let bar = div()
            .flex_none()
            .px(px(14.))
            .py(px(10.))
            .border_b_1()
            .border_color(colors.border.alpha(0.25))
            .flex()
            .items_center()
            .gap(px(8.));
        if diff {
            let file = state.file.as_ref()?;
            Some(
                bar.child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_ellipsis_start()
                        .font_family(MONO_FONT_FAMILY)
                        .text_size(px(13.))
                        .child(file.path.clone()),
                )
                .child(status_badge(&file.status, colors)),
            )
        } else {
            let page = state.page.as_ref()?;
            let unit = if page.file_count == 1 {
                "file"
            } else {
                "files"
            };
            Some(
                bar.child(git_branch_icon(px(16.), colors.muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(page.branch.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(8.))
                            .py(px(3.))
                            .rounded_full()
                            .bg(colors.surface)
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child(format!("{} {unit}", page.file_count)),
                    ),
            )
        }
    }

    fn render_checkout_body(&self, diff: bool, cx: &Context<Self>) -> AnyElement {
        let colors = self.theme.colors;
        let state = &self.remote.checkout;
        let (symbol, message, retry) = if self.remote.connecting {
            (MobileIcon::SpinnerGap, "Connecting to desktop…", false)
        } else if !self.remote.connected() {
            (MobileIcon::WarningCircle, "Desktop is offline.", true)
        } else if let Some(error) = &state.error {
            (MobileIcon::WarningCircle, error.as_str(), true)
        } else if diff {
            match &state.patch {
                Some(patch) if !patch.is_empty() => {
                    return div()
                        .flex_1()
                        .min_h_0()
                        .overflow_hidden()
                        .child(patch.render(colors))
                        .into_any_element();
                }
                Some(_) => (MobileIcon::Info, "No text diff for this change.", false),
                None => (MobileIcon::SpinnerGap, "Loading diff…", false),
            }
        } else {
            match state
                .page
                .as_ref()
                .filter(|page| page.offset == state.offset)
            {
                Some(page) if !page.files.is_empty() => {
                    return self.render_checkout_files(page, cx);
                }
                Some(_) => (MobileIcon::CheckCircle, "Working copy is clean.", false),
                None => (MobileIcon::SpinnerGap, "Loading changes…", false),
            }
        };
        let icon_color = match symbol {
            MobileIcon::CheckCircle => colors.success,
            MobileIcon::WarningCircle => colors.warning,
            _ => colors.muted,
        };
        let glyph = icon(symbol, px(26.));
        let glyph = if symbol == MobileIcon::SpinnerGap {
            glyph
                .with_animation(
                    "checkout-loading",
                    Animation::new(Duration::from_millis(800)).repeat(),
                    |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
                )
                .into_any_element()
        } else {
            glyph.into_any_element()
        };
        div()
            .flex_1()
            .min_h_0()
            .px(px(20.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .child(div().text_color(icon_color).child(glyph))
            .child(
                div()
                    .text_size(px(14.))
                    .text_color(colors.text)
                    .text_center()
                    .child(message.to_owned()),
            )
            .when(retry, |state| {
                state.child(
                    checkout_surface_button("checkout-retry", "Retry", colors)
                        .on_click(cx.listener(|this, _, _, cx| this.retry_checkout(cx))),
                )
            })
            .into_any_element()
    }

    fn render_checkout_files(&self, page: &CheckoutPage, cx: &Context<Self>) -> AnyElement {
        let colors = self.theme.colors;
        let rows = page.files.iter().enumerate().map(|(i, file)| {
            let (directory, filename) = file.path.rsplit_once('/').unzip();
            let name = filename.unwrap_or(&file.path).to_owned();
            let (kind, layer) = file.status.split_once(" · ").unzip();
            let kind = kind.unwrap_or(&file.status);
            let file = file.clone();
            div()
                .id(("checkout-file", i))
                .min_h(px(52.))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(colors.panel)
                .flex()
                .items_center()
                .gap(px(10.))
                .role(Role::Button)
                .aria_label(format!("{} · {}", file.path, file.status))
                .active(|row| row.bg(colors.highlight))
                .child(status_glyph_badge(kind, colors))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .when(directory.is_some() || layer.is_some(), |path| {
                            path.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .when_some(directory, |caption, directory| {
                                        caption.child(
                                            div()
                                                .min_w_0()
                                                .truncate()
                                                .text_ellipsis_start()
                                                .child(format!("{directory}/")),
                                        )
                                    })
                                    .when_some(layer, |caption, layer| {
                                        let label = if directory.is_some() {
                                            format!("· {layer}")
                                        } else {
                                            layer.to_owned()
                                        };
                                        caption.child(
                                            div()
                                                .flex_none()
                                                .max_w(px(96.))
                                                .truncate()
                                                .child(label),
                                        )
                                    }),
                            )
                        })
                        .child(
                            div()
                                .truncate()
                                .text_ellipsis_middle()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(colors.text)
                                .child(name),
                        ),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(colors.subtle)
                        .child(icon(MobileIcon::CaretRight, px(14.))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_checkout_diff(file.clone(), cx);
                }))
        });
        let pages = [
            (
                page.offset > 0,
                "checkout-previous",
                "Previous files",
                page.offset.saturating_sub(CHECKOUT_PAGE_SIZE),
            ),
            (
                page.more,
                "checkout-more",
                "More files",
                page.offset + page.files.len(),
            ),
        ];
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("checkout-files-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .children(rows),
            )
            .when(page.offset > 0 || page.more, |body| {
                body.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .py(px(8.))
                        .border_t_1()
                        .border_color(colors.border.alpha(0.25))
                        .flex()
                        .gap(px(8.))
                        .children(pages.into_iter().filter(|(show, ..)| *show).map(
                            |(_, id, label, offset)| {
                                checkout_surface_button(id, label, colors)
                                    .flex_1()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.refresh_checkout(offset, cx);
                                    }))
                            },
                        )),
                )
            })
            .into_any_element()
    }
}

fn status_color(kind: &str, colors: Colors) -> Rgba {
    match kind {
        "A" | "?" => colors.success,
        "D" => colors.error,
        "M" | "R" => colors.warning,
        _ => colors.muted,
    }
}

fn status_glyph_badge(kind: &str, colors: Colors) -> Div {
    let color = status_color(kind, colors);
    div()
        .size(px(26.))
        .flex_none()
        .rounded(px(7.))
        .bg(color.alpha(0.12))
        .flex()
        .items_center()
        .justify_center()
        .font_family(MONO_FONT_FAMILY)
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .text_color(color)
        .child(div().min_w_0().truncate().child(kind.to_owned()))
}

fn status_badge(status: &str, colors: Colors) -> Div {
    let kind = status.split_once(" · ").map_or(status, |(kind, _)| kind);
    let color = status_color(kind, colors);
    div()
        .max_w(px(112.))
        .px(px(7.))
        .py(px(3.))
        .rounded_full()
        .bg(color.alpha(0.12))
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .truncate()
        .child(status.to_owned())
}

fn checkout_surface_button(id: &'static str, label: &'static str, colors: Colors) -> Stateful<Div> {
    div()
        .id(id)
        .min_h(px(44.))
        .px(px(12.))
        .rounded(px(8.))
        .bg(colors.surface)
        .border_1()
        .border_color(colors.border.alpha(0.5))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .text_color(colors.text)
        .role(Role::Button)
        .aria_label(label)
        .active(|button| button.bg(colors.highlight))
        .child(label)
}
