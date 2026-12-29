use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct QuestionRequest {
    /// Correlates answers and explicit resolution, independently of turn completion.
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub blocking: bool,
    #[n(2)]
    pub questions: Vec<Question>,
}

#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct Question {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub header: String,
    #[n(2)]
    pub prompt: String,
    #[n(3)]
    pub options: Vec<QuestionOption>,
    #[n(4)]
    pub allow_free_text: bool,
    #[n(5)]
    pub secret: bool,
}

impl Question {
    pub fn accepts_answer(&self, value: &str) -> bool {
        !value.trim().is_empty()
            && (self.allow_free_text || self.options.iter().any(|option| option.label == value))
    }
}

#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct QuestionOption {
    #[n(0)]
    pub label: String,
    #[n(1)]
    pub description: String,
}

#[derive(
    Clone, Debug, Deserialize, Eq, PartialEq, Serialize, minicbor::Encode, minicbor::Decode,
)]
pub struct QuestionResponse {
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub answers: BTreeMap<String, Vec<String>>,
    #[n(2)]
    pub cancelled: bool,
}
