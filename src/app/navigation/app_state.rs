use crate::app::*;

pub(in crate::app) struct NavigationState {
    pub(in crate::app) picker: Option<navigation::PickerState>,
    pub(in crate::app) pending_model_access: Option<PendingModelAccess>,
    pub(in crate::app) picker_return_focus: Option<FocusHandle>,
    pub(in crate::app) search: Entity<InputState>,
    pub(in crate::app) message_hit: Option<crate::storage::MessageHit>,
    pub(in crate::app) session_filter: String,
    pub(in crate::app) search_focus: FocusHandle,
    pub(in crate::app) chat: ui::navigation::ChatNavigation,
    pub(in crate::app) _search_subscription: Subscription,
}

pub(in crate::app) struct PendingModelAccess {
    pub(in crate::app) focus: FocusHandle,
    pub(in crate::app) model: Model,
    pub(in crate::app) modes: Vec<runtime::HarnessAccessMode>,
    pub(in crate::app) effort: Option<String>,
    pub(in crate::app) apply_effort: bool,
    pub(in crate::app) return_focus: Option<FocusHandle>,
}

impl FarcasterApp {
    pub(in crate::app) fn update_session_filter(&mut self, cx: &mut Context<Self>) {
        let query = self.navigation.search.read(cx).value();
        let query = query.trim();
        self.navigation.session_filter = query.to_lowercase();
        self.notify_session_rail(cx);
        self.send(RuntimeCommand::LoadSessions(query.to_owned()), cx);
    }

    pub(in crate::app) fn clear_session_filter(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sessions.status_filter = None;
        if !self.navigation.search.read(cx).value().is_empty() {
            self.navigation
                .search
                .update(cx, |input, cx| input.set_value("", window, cx));
            // Programmatic changes don't emit InputEvent::Change.
            self.update_session_filter(cx);
        }
    }
}
