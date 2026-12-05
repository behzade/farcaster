#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComposerAction {
    Send,
    Steer,
    Stop,
    Run,
}

impl ComposerAction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Send => "Send",
            Self::Steer => "Steer",
            Self::Stop => "Stop",
            Self::Run => "Run",
        }
    }
}

pub fn composer_primary_action(
    has_content: bool,
    can_submit: bool,
    exact_command: bool,
    running: bool,
) -> Option<ComposerAction> {
    if !can_submit {
        return None;
    }
    if !has_content {
        return running.then_some(ComposerAction::Stop);
    }
    Some(if running {
        ComposerAction::Steer
    } else if exact_command {
        ComposerAction::Run
    } else {
        ComposerAction::Send
    })
}
