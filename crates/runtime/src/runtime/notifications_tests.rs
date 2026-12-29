use super::*;

#[test]
fn ordinary_extension_notifications_do_not_request_desktop_attention() {
    for tone in [
        crate::protocol::NotifyTone::Info,
        crate::protocol::NotifyTone::Warning,
        crate::protocol::NotifyTone::Error,
    ] {
        let request = ExtensionUiRequest::Notify {
            id: "notice".into(),
            message: "MCP: 1 servers connected (5 tools)".into(),
            tone,
        };
        assert!(interaction_notification("actor", &request, None).is_none());
    }
}

#[test]
fn explicit_desktop_notification_keeps_its_title_body_and_target() {
    let request = ExtensionUiRequest::Notify {
        id: "attention".into(),
        message: "\u{1f}farcaster-notification\u{1f}Finished\u{1f}Ready for review".into(),
        tone: crate::protocol::NotifyTone::Info,
    };
    let target = Some((PathBuf::from("/session"), PathBuf::from("/project")));
    assert!(matches!(
        interaction_notification("actor", &request, target.clone()),
        Some(RuntimeEvent::SystemNotification { title, body, target: actual, .. })
            if title == "Finished" && body == "Ready for review" && actual == target
    ));
    let (mut owner, events) = super::super::tests::owner_without_process(PathBuf::from("/project"));
    owner.apply_process_item(SessionEvent::Interaction(request.clone()));
    assert!(
        matches!(events.try_recv(), Ok(RuntimeEvent::ExtensionUi { request: actual, .. })
        if actual == request)
    );
    assert!(owner.snapshot.conversation.items.is_empty());
}

#[test]
fn informational_extension_events_update_transcript_without_a_toast() {
    let (mut owner, events) = super::super::tests::owner_without_process(PathBuf::from("/project"));
    let message = "MCP: 1 servers connected (5 tools)";
    let change = owner.apply_process_item(SessionEvent::Interaction(ExtensionUiRequest::Notify {
        id: "notice".into(),
        message: message.into(),
        tone: crate::protocol::NotifyTone::Info,
    }));
    assert!(matches!(change, SnapshotChange::Immediate));
    assert_eq!(owner.snapshot.conversation.items.len(), 1);
    assert_eq!(
        owner.snapshot.conversation.items[0].kind,
        TranscriptKind::Notice
    );
    assert_eq!(
        owner.snapshot.conversation.items[0].complete_text(),
        message
    );
    owner.publish();
    assert!(
        matches!(events.try_recv(), Ok(RuntimeEvent::Snapshot { snapshot, .. })
        if snapshot.transcript_presentation().items[0].complete_text() == message)
    );
    assert!(events.try_iter().next().is_none());
}

#[test]
fn completion_uses_full_reply_from_current_turn() {
    let mut conversation = ConversationState::default();
    let user = conversation.push_local_user("Fix it".into(), 0, false);
    let mut reply = (*user).clone();
    reply.kind = TranscriptKind::Assistant;
    reply.stream_chunks = Arc::new(vec![Arc::from("Fixed the bug. ")]);
    reply.text = "Checks passed.".into();
    conversation.items.push(Arc::new(reply));
    assert_eq!(
        completion_text(&conversation).as_deref(),
        Some("Fixed the bug. Checks passed.")
    );
    conversation.push_local_user("Next task".into(), 0, false);
    assert_eq!(completion_text(&conversation), None);
}

#[test]
fn empty_results_keep_the_project_out_of_the_preview() {
    let (owner, events) = super::super::tests::owner_without_process("/work/project".into());
    owner.notify_turn_result();
    assert!(matches!(
        events.try_recv(),
        Ok(RuntimeEvent::SystemNotification { title, body, .. })
            if title == "project" && body.is_empty()
    ));
}

#[test]
fn input_notifications_keep_the_request_identity_and_omit_private_content() {
    let request = ExtensionUiRequest::Confirm {
        id: "permission".into(),
        title: "Allow command?".into(),
        message: "Command".into(),
        timeout: None,
    };
    let target = Some((PathBuf::from("/session"), PathBuf::from("/project")));
    assert!(
        matches!(interaction_notification("actor", &request, target.clone()),
            Some(RuntimeEvent::SystemNotification { kind: NotificationKind::Question(id), target: actual, body, .. })
                if id == input_id("actor", "permission") && actual == target && body == "Allow command?\nCommand")
    );
    for request in [
        ExtensionUiRequest::Editor {
            id: "editor".into(),
            title: "Edit".into(),
            prefill: Some("private text".into()),
        },
        ExtensionUiRequest::Questions(agents::QuestionRequest {
            id: "secret".into(),
            blocking: true,
            questions: vec![agents::Question {
                id: "token".into(),
                header: String::new(),
                prompt: "private text".into(),
                options: vec![],
                allow_free_text: true,
                secret: true,
            }],
        }),
    ] {
        assert!(matches!(interaction_notification("actor", &request, None),
            Some(RuntimeEvent::SystemNotification { body, .. }) if !body.contains("private text")));
    }
}
