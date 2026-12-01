use std::{sync::Arc, time::Duration};

use super::{Overlay, SessionScreen, remote::request};
use crate::views::checkout_diff::CheckoutDiff;
use farcaster_pairing::sessions::{
    CHECKOUT_PAGE_SIZE, CheckoutFile, CheckoutPage, CheckoutQuery, RemoteRequest as Request,
    RemoteResponse as Response,
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, BackGesturePhase, Context, Edges, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    px,
};

#[derive(Default)]
pub(super) struct Checkout {
    task: Option<Task<()>>,
    page: Option<CheckoutPage>,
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
                let offset = self
                    .remote
                    .checkout
                    .page
                    .as_ref()
                    .map_or(0, |page| page.offset);
                self.refresh_checkout(offset, cx);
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
        self.remote.checkout.file = None;
        self.remote.checkout.patch = None;
        self.remote.checkout.error = None;
        let (Some(client), Some(session)) =
            (self.remote.client.clone(), self.remote.selected.as_ref())
        else {
            return;
        };
        let selected = session.id;
        let session = session.submission_target();
        self.remote.checkout.task = Some(cx.spawn(async move |weak, cx| {
            loop {
                let result = request(
                    client.clone(),
                    Request::Checkout {
                        session,
                        query: CheckoutQuery::Files { offset },
                    },
                )
                .await;
                let again = weak
                    .update(cx, |this, cx| {
                        if this.remote_selected_key() != Some(selected) {
                            return false;
                        }
                        let state = &mut this.remote.checkout;
                        match result {
                            Ok(Response::CheckoutFiles(page)) => {
                                state.page = Some(page);
                                state.error = None;
                            }
                            other => {
                                state.page = None;
                                state.error = Some(unavailable(other));
                            }
                        }
                        cx.notify();
                        state.error.is_none()
                    })
                    .unwrap_or(false);
                if !again {
                    break;
                }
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
                        if patch.is_empty() {
                            patch = "No text diff for this change.".into();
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

    pub(super) fn render_checkout(&self, insets: Edges<Pixels>, cx: &Context<Self>) -> AnyElement {
        let colors = self.theme.colors;
        let state = &self.remote.checkout;
        let diff = self.overlay == Overlay::CheckoutDiff;
        let label = state
            .file
            .as_ref()
            .map_or_else(|| self.checkout_label(), |file| file.path.clone());
        let mut body = div()
            .id(if diff {
                "checkout-diff-body"
            } else {
                "checkout-files-body"
            })
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(14.))
            .py(px(8.))
            .text_size(px(14.));
        if !self.remote.connected() {
            body = body.child("Desktop is offline.");
        } else if let Some(error) = &state.error {
            body = body.child(error.clone());
        } else if diff {
            if let Some(patch) = &state.patch {
                body = body
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .child(patch.render(colors));
            } else {
                body = body.child("Loading diff…");
            }
        } else if let Some(page) = &state.page {
            if page.files.is_empty() {
                body = body.child("Working copy is clean.");
            }
            for (i, file) in page.files.iter().enumerate() {
                let file = file.clone();
                body = body.child(
                    div()
                        .id(("checkout-file", i))
                        .min_h(px(48.))
                        .py(px(6.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .border_b_1()
                        .border_color(colors.border)
                        .child(file.path.clone())
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted)
                                .child(file.status.clone()),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.open_checkout_diff(file.clone(), cx)
                        })),
                );
            }
            for (show, text, offset) in [
                (
                    page.offset > 0,
                    "Previous files",
                    page.offset.saturating_sub(CHECKOUT_PAGE_SIZE),
                ),
                (page.more, "More files", page.offset + page.files.len()),
            ] {
                if show {
                    body =
                        body.child(
                            div()
                                .id(text)
                                .h(px(44.))
                                .flex()
                                .items_center()
                                .text_color(colors.link)
                                .child(text)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.refresh_checkout(offset, cx)
                                })),
                        );
                }
            }
        } else {
            body = body.child("Loading changes…");
        }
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
                    .px(px(14.))
                    .bg(colors.composer)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("checkout-back")
                            .h(px(44.))
                            .flex()
                            .items_center()
                            .text_color(colors.link)
                            .child(if diff { "‹ Changes" } else { "‹ Chat" })
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_overlays(window, cx)),
                            ),
                    )
                    .when(!diff, |bar| {
                        bar.child(
                            div()
                                .id("checkout-refresh")
                                .h(px(44.))
                                .flex()
                                .items_center()
                                .text_color(colors.link)
                                .child("Refresh")
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.refresh_checkout(0, cx)),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .px(px(14.))
                    .py(px(8.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label),
            )
            .child(body)
            .into_any_element()
    }
}
