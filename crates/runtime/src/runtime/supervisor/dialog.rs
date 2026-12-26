use super::{ExtensionUiRequest, ExtensionUiResponse};
use crate::agents::{Question, QuestionOption, QuestionRequest, QuestionResponse};

const NO: &str = "No";
const YES: &str = "Yes";
const INVALID_ANSWER: &str = "Choose or enter an answer for each question.";
pub(super) const STALE_QUESTION: &str = "This question is no longer pending.";

pub(super) struct ActiveDialog {
    pub(super) request: ExtensionUiRequest,
    // A backend can reuse a dialog id. A phone answer must match this instance.
    instance: uuid::Uuid,
}

impl From<ExtensionUiRequest> for ActiveDialog {
    fn from(request: ExtensionUiRequest) -> Self {
        Self {
            request,
            instance: uuid::Uuid::new_v4(),
        }
    }
}

impl ActiveDialog {
    pub(super) fn paired_question(&self) -> Option<QuestionRequest> {
        let (header, prompt, labels) = match &self.request {
            ExtensionUiRequest::Questions(request) => return Some(request.clone()),
            ExtensionUiRequest::Select { title, options, .. } => {
                ("Choose an option".into(), title, options.clone())
            }
            ExtensionUiRequest::Confirm { title, message, .. } => {
                (title.clone(), message, vec![NO.into(), YES.into()])
            }
            _ => return None,
        };
        let id = self.instance.to_string();
        Some(QuestionRequest {
            id: id.clone(),
            blocking: true,
            questions: vec![Question {
                id,
                header,
                prompt: prompt.clone(),
                options: labels
                    .into_iter()
                    .map(|label| QuestionOption {
                        label,
                        description: String::new(),
                    })
                    .collect(),
                allow_free_text: false,
                secret: false,
            }],
        })
    }

    pub(super) fn paired_response(
        &self,
        response: &QuestionResponse,
    ) -> Result<ExtensionUiResponse, &'static str> {
        let answer = |id: &str| match response.answers.get(id)?.as_slice() {
            [value] => Some(value),
            _ => None,
        };
        let id = match &self.request {
            ExtensionUiRequest::Questions(form) if form.id == response.id => {
                let answered = |q: &Question| answer(&q.id).is_some_and(|v| q.accepts_answer(v));
                if !response.cancelled
                    && (form.questions.is_empty()
                        || form.questions.len() != response.answers.len()
                        || !form.questions.iter().all(answered))
                {
                    return Err(INVALID_ANSWER);
                }
                return Ok(ExtensionUiResponse::Questions(response.clone()));
            }
            ExtensionUiRequest::Select { id, .. } | ExtensionUiRequest::Confirm { id, .. }
                if self.instance.to_string() == response.id =>
            {
                id.clone()
            }
            _ => return Err(STALE_QUESTION),
        };
        if response.cancelled {
            return Ok(ExtensionUiResponse::Cancelled {
                id,
                cancelled: true,
            });
        }
        let value = answer(&response.id)
            .filter(|value| response.answers.len() == 1 && !value.trim().is_empty())
            .ok_or(INVALID_ANSWER)?;
        match &self.request {
            ExtensionUiRequest::Select { options, .. } if options.contains(value) => {
                Ok(ExtensionUiResponse::Value {
                    id,
                    value: value.clone(),
                })
            }
            ExtensionUiRequest::Confirm { .. } if matches!(value.as_str(), YES | NO) => {
                Ok(ExtensionUiResponse::Confirmed {
                    id,
                    confirmed: value == YES,
                })
            }
            _ => Err(INVALID_ANSWER),
        }
    }
}
