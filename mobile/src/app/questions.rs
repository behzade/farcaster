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
            .when(
                !q.header.is_empty() || request.questions.len() > 1,
                |panel| {
                    let heading = if request.questions.len() > 1 {
                        let counter = format!("{}/{}", form.index + 1, request.questions.len());
                        if q.header.is_empty() {
                            counter
                        } else {
                            format!("{} · {counter}", q.header)
                        }
                    } else {
                        q.header.clone()
                    };
                    panel.child(
                        div()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .child(heading),
                    )
                },
            )
            .child(
                div()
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
                        row.on_click(cx.listener(move |screen, _, window, cx| {
                            screen.answer_question(key, Some(value.clone()), window, cx);
                        }))
                    })
            }))
            .when(q.allow_free_text, |panel| {
                panel.child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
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
                                .ghost()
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

    fn answer_question(
        &mut self,
        key: gpui::EntityId,
        choice: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(client) = self.remote.client.clone() else {
            return;
        };
        let selected = self.remote_selected_key();
        let Some(form) = self.question_form.as_mut().filter(|f| {
            Some(f.session) == selected
                && self.remote.question.as_ref() == Some(&f.request)
                && f.input.entity_id() == key
                && !f.sending
        }) else {
            return;
        };
        let value = choice.unwrap_or_else(|| form.input.read(cx).value().to_string());
        let question = &form.request.questions[form.index];
        if !question.accepts_answer(&value) {
            return;
        }
        form.answers.insert(question.id.clone(), vec![value]);
        form.error = None;
        if let Some(next) = form.request.questions.get(form.index + 1) {
            form.index += 1;
            form.input = cx.new(|cx| InputState::new(window, cx).masked(next.secret));
            cx.notify();
            return;
        }
        form.sending = true;
        let message = RemoteRequest::AnswerQuestions {
            session: form.session,
            response: QuestionResponse {
                id: form.request.id.clone(),
                answers: form.answers.clone(),
                cancelled: false,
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
                            Ok(RemoteResponse::Rejected(error)) => error,
                            Err(error) => remote::connection_error(error),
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
