use std::collections::BTreeMap;

use farcaster_pairing::sessions::{
    MachineSessionId, QuestionRequest, QuestionResponse, RemoteRequest, RemoteResponse,
};
use gpui::component::{
    Disableable as _,
    button::{Button, ButtonVariants as _},
    input::{Input, InputState},
};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window,
    div, px,
};

use super::{SessionScreen, remote};

pub(super) struct QuestionForm {
    session: MachineSessionId,
    request: QuestionRequest,
    index: usize,
    answers: BTreeMap<String, Vec<String>>,
    input: Entity<InputState>,
    pub(super) sending: bool,
    error: Option<String>,
}

impl QuestionForm {
    fn select_question(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<SessionScreen>,
    ) {
        let question = &self.request.questions[index];
        let value = self
            .answers
            .get(&question.id)
            .and_then(|values| values.first())
            .filter(|_| question.allow_free_text)
            .cloned()
            .unwrap_or_default();
        self.index = index;
        self.input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(question.secret)
                .default_value(value)
        });
        self.error = None;
    }
}

impl SessionScreen {
    pub(super) fn question_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some((session, request)) = self
            .remote_selected_key()
            .zip(self.remote.question.as_ref())
            .filter(|(_, r)| !r.questions.is_empty())
        else {
            self.question_form = None;
            return None;
        };
        if self
            .question_form
            .as_ref()
            .is_none_or(|form| form.session != session || form.request != *request)
        {
            self.question_form = Some(QuestionForm {
                session,
                request: request.clone(),
                index: 0,
                answers: Default::default(),
                input: cx.new(|cx| InputState::new(window, cx).masked(request.questions[0].secret)),
                sending: false,
                error: None,
            });
        }
        let form = self.question_form.as_ref()?;
        let q = &request.questions[form.index];
        let key = form.input.entity_id();
        let enabled = self.remote.connected() && !form.sending;
        let colors = self.theme.colors;
        let heading = if request.questions.len() > 1 {
            let counter = format!("{}/{}", form.index + 1, request.questions.len());
            if q.header.is_empty() {
                counter
            } else {
                format!("{} · {counter}", q.header)
            }
        } else if q.header.is_empty() {
            "Question".into()
        } else {
            q.header.clone()
        };
        let panel = div()
            .id("session-question")
            .overflow_y_scroll()
            .max_h(window.fully_visible_bounds().size.height * 0.4)
            .px(px(14.))
            .py(px(8.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(colors.composer)
            .border_t_1()
            .border_color(colors.border.alpha(0.5))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child(heading),
                    )
                    .when(form.index > 0, |row| {
                        row.child(
                            Button::new("back-question")
                                .ghost()
                                .min_h(px(44.))
                                .label("Back")
                                .disabled(!enabled)
                                .on_click(cx.listener(move |screen, _, window, cx| {
                                    screen.back_question(key, window, cx);
                                })),
                        )
                    })
                    .child(
                        Button::new("cancel-question")
                            .ghost()
                            .min_h(px(44.))
                            .label("Cancel")
                            .disabled(!enabled)
                            .on_click(cx.listener(move |screen, _, _, cx| {
                                screen.cancel_question(key, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(q.prompt.clone()),
            )
            .children(q.options.iter().enumerate().map(|(index, option)| {
                let value = option.label.clone();
                div()
                    .id(("question-option", index))
                    .role(gpui::Role::Button)
                    .aria_label(option.label.clone())
                    .aria_description(option.description.clone())
                    .min_h(px(44.))
                    .justify_center()
                    .flex_none()
                    .rounded(px(6.))
                    .bg(colors.panel)
                    .border_1()
                    .border_color(colors.border.alpha(0.4))
                    .px(px(10.))
                    .py(px(8.))
                    .flex()
                    .flex_col()
                    .child(option.label.clone())
                    .when(!option.description.is_empty(), |row| {
                        row.child(
                            div()
                                .text_size(px(12.))
                                .text_color(colors.muted)
                                .child(option.description.clone()),
                        )
                    })
                    .when(enabled, |row| {
                        row.active(|row| row.bg(colors.highlight))
                            .on_click(cx.listener(move |screen, _, window, cx| {
                                screen.answer_question(key, Some(value.clone()), window, cx);
                            }))
                    })
                    .when(!enabled, |row| row.opacity(0.55))
            }))
            .when(q.allow_free_text, |panel| {
                panel.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            div().min_w_0().flex_1().child(
                                Input::new(&form.input)
                                    .w_full()
                                    .aria_label(q.prompt.clone())
                                    .disabled(!enabled),
                            ),
                        )
                        .child(
                            Button::new("submit-question")
                                .primary()
                                .min_h(px(44.))
                                .label("Submit")
                                .disabled(!enabled)
                                .on_click(cx.listener(move |screen, _, window, cx| {
                                    screen.answer_question(key, None, window, cx)
                                })),
                        ),
                )
            })
            .when_some(form.error.clone(), |panel, error| {
                panel.child(div().text_color(colors.error).child(error))
            });
        Some(panel.into_any_element())
    }

    fn active_question_form(&mut self, key: gpui::EntityId) -> Option<&mut QuestionForm> {
        let selected = self.remote_selected_key();
        self.question_form.as_mut().filter(|form| {
            self.remote.connected()
                && Some(form.session) == selected
                && self.remote.question.as_ref() == Some(&form.request)
                && form.input.entity_id() == key
                && !form.sending
        })
    }

    fn back_question(&mut self, key: gpui::EntityId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = self.active_question_form(key).filter(|form| form.index > 0) else {
            return;
        };
        form.select_question(form.index - 1, window, cx);
        cx.notify();
    }

    fn cancel_question(&mut self, key: gpui::EntityId, cx: &mut Context<Self>) {
        self.submit_question_response(key, true, cx);
    }

    fn answer_question(
        &mut self,
        key: gpui::EntityId,
        choice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.active_question_form(key) else {
            return;
        };
        let value = choice.unwrap_or_else(|| form.input.read(cx).value().to_string());
        let question = &form.request.questions[form.index];
        if !question.accepts_answer(&value) {
            return;
        }
        form.answers.insert(question.id.clone(), vec![value]);
        if form.index + 1 < form.request.questions.len() {
            form.select_question(form.index + 1, window, cx);
            cx.notify();
            return;
        }
        self.submit_question_response(key, false, cx);
    }

    fn submit_question_response(
        &mut self,
        key: gpui::EntityId,
        cancelled: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let Some(form) = self.active_question_form(key) else {
            return;
        };
        form.sending = true;
        form.error = None;
        let message = RemoteRequest::AnswerQuestions {
            session: form.session,
            response: QuestionResponse {
                id: form.request.id.clone(),
                answers: if cancelled {
                    Default::default()
                } else {
                    form.answers.clone()
                },
                cancelled,
            },
        };
        cx.spawn(async move |weak, cx| {
            let result = remote::request(client, message).await;
            let _ = weak.update(cx, |screen, cx| {
                let Some(form) = screen
                    .question_form
                    .as_mut()
                    .filter(|form| form.input.entity_id() == key)
                else {
                    return;
                };
                match result {
                    Ok(RemoteResponse::Submitted) => {}
                    other => {
                        form.sending = false;
                        form.error = Some(match other {
                            Ok(RemoteResponse::Rejected(error)) => error.to_string(),
                            Err(error) => remote::connection_error(error),
                            _ if cancelled => "Could not cancel the question.".into(),
                            _ => "Could not send the answer.".into(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
