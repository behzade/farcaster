use super::*;

#[test]
fn native_events_consume_each_occurrence_once_and_keep_image_identity() {
    let mut pending = Deliveries::default();
    let image = PromptImage::new("aGVsbG8=".into(), "image/png".into());
    pending.submitted("image".into(), PromptMode::Steer, "2", &[image]);
    pending.submitted("follow-up".into(), PromptMode::FollowUp, "2", &[]);
    for id in ["first", "second"] {
        pending.submitted(id.into(), PromptMode::Steer, "2", &[]);
    }
    pending.submitted("normal".into(), PromptMode::Normal, "2", &[]);
    let mut event = json!({"type":"message_start", "message":{"role":"user", "content":"2"}});
    assert!(matches!(
        pending.observe(&event),
        Some(SessionEvent::Stderr(_))
    ));
    assert_eq!(pending.0.len(), 5);
    event["type"] = "message_end".into();
    for id in ["normal", "first", "second", "follow-up"] {
        let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
            panic!("missing receipt")
        };
        assert_eq!(receipt.value()["submissionId"], id);
        assert_eq!(receipt.value()["status"], "delivered");
    }
    assert!(pending.observe(&event).is_none());
    event["message"]["content"] = pending.0[0].2.clone();
    let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
        panic!("missing image receipt")
    };
    assert_eq!(receipt.value()["submissionId"], "image");
    assert!(pending.0.is_empty());
}

#[test]
fn malformed_receipts_keep_pending_delivery_and_valid_receipts_keep_native_fields() {
    let mut pending = Deliveries::default();
    pending.submitted("id".into(), PromptMode::Normal, "hello", &[]);
    let mut event = json!({
        "type": "message_end",
        "message": {
            "role": "user",
            "content": [{"type":"text", "text":"hello"}],
            "queued": "invalid",
            "timestamp": 123,
        },
    });
    assert!(pending.observe(&event).is_none());
    assert!(!pending.is_empty());
    event["message"]["queued"] = false.into();
    let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
        panic!("missing valid receipt")
    };
    let message = receipt.prompt_delivery().unwrap().message.as_ref().unwrap();
    assert_eq!(message.metadata["timestamp"], 123);
    assert_eq!(message.content, event["message"]["content"]);
    assert!(message.delivery_tracked);
    assert!(pending.is_empty());
}

const RESIZE_NOTE: &str = "[Image: original 3840x2160, displayed at 2000x1125. Multiply coordinates by 1.92 to map to original image.]";

fn resized_screenshot(kind: &str, note: &str) -> Value {
    json!({
        "type": kind,
        "message": {
            "role": "user",
            "content": [
                {"type":"text", "text":format!("inspect this\n\n{note}")},
                {"type":"image", "data":"Y29tcHJlc3NlZA==", "mimeType":"image/jpeg"},
            ],
        },
    })
}

#[test]
fn expanded_skills_keep_their_delivery_id_and_hide_the_expansion() {
    let plain = json!({"type":"message_end", "message":{"role":"user",
        "content":[{"type":"text", "text":"inspect this"}]}});
    let image = PromptImage::new("b3JpZ2luYWw=".into(), "image/png".into());
    for (mut event, images) in [
        (plain, &[][..]),
        (resized_screenshot("message_end", RESIZE_NOTE), &[image][..]),
    ] {
        let mut pending = Deliveries::default();
        for (id, args) in [("other", "later"), ("skill", " inspect this ")] {
            pending.submitted(
                id.into(),
                PromptMode::Steer,
                &format!("/skill:review {args}"),
                images,
            );
        }
        let text = &mut event["message"]["content"][0]["text"];
        let args = text.as_str().expect("skill arguments").to_owned();
        *text = format!(
            "<skill name=\"review\" location=\"/private/SKILL.md\">\nReferences are relative to /private.\n\nSecret instructions\n</skill>\n\n{args}"
        ).into();
        super::super::tool::annotate_pi_value(&mut event);
        let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
            panic!("missing skill receipt")
        };
        let delivery = receipt.prompt_delivery().expect("delivery");
        assert_eq!(delivery.submission_id, "skill");
        let mut history = farcaster_conversation::ConversationState::default();
        history.replace_history(&[delivery.message.as_ref().expect("user message").value()]);
        let row = farcaster_conversation::display::Row::from_item(0, &history.items[0]);
        assert_eq!(row.text, format!("/skill:review {args}"));
        assert!(
            row.html
                .expect("skill markup")
                .contains("<code>/skill:review</code>")
        );
        assert!(row.output.is_empty());
        assert!(pending.observe(&event).is_none());
    }
}

#[test]
fn resized_screenshots_emit_one_receipt_with_the_native_message() {
    for mode in [PromptMode::Normal, PromptMode::Steer, PromptMode::FollowUp] {
        let mut pending = Deliveries::default();
        let png = PromptImage::new("b3JpZ2luYWw=".into(), "image/png".into());
        pending.submitted("screenshot".into(), mode, "inspect this", &[png]);
        pending.submitted("text only".into(), mode, "inspect this", &[]);

        let mut event = resized_screenshot("message_start", RESIZE_NOTE);
        assert!(matches!(
            pending.observe(&event),
            Some(SessionEvent::Stderr(_))
        ));
        event["type"] = "message_end".into();
        let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
            panic!("missing resized screenshot receipt")
        };
        let receipt = receipt.prompt_delivery().unwrap();
        assert_eq!(receipt.submission_id, "screenshot");
        let message = receipt.message.as_ref().unwrap();
        assert_eq!(message.content, event["message"]["content"]);
        assert_eq!(message.prompt_mode, Some(mode));
        assert_eq!(message.queued, mode != PromptMode::Normal);
        assert!(pending.observe(&event).is_none());
        assert_eq!(pending.0.len(), 1);
    }
}

#[test]
fn resized_image_fallback_does_not_guess_between_pending_prompts() {
    let mut pending = Deliveries::default();
    for (id, mode, data) in [
        ("steer", PromptMode::Steer, "Zmlyc3Q="),
        ("follow-up", PromptMode::FollowUp, "c2Vjb25k"),
    ] {
        let image = PromptImage::new(data.into(), "image/png".into());
        pending.submitted(id.into(), mode, "inspect this", &[image]);
    }
    let event = resized_screenshot("message_end", RESIZE_NOTE);
    assert!(pending.observe(&event).is_none());
    assert_eq!(pending.0.len(), 2);

    let image = PromptImage::new("Y29tcHJlc3NlZA==".into(), "image/jpeg".into());
    pending.submitted(
        "exact".into(),
        PromptMode::FollowUp,
        &format!("inspect this\n\n{RESIZE_NOTE}"),
        &[image],
    );
    let Some(SessionEvent::Activity(receipt)) = pending.observe(&event) else {
        panic!("missing exact receipt")
    };
    assert_eq!(receipt.prompt_delivery().unwrap().submission_id, "exact");
    assert_eq!(pending.0.len(), 2);
}

#[test]
fn resized_image_fallback_requires_the_note_and_does_not_match_dropped_images() {
    let mut pending = Deliveries::default();
    let image = PromptImage::new("b3JpZ2luYWw=".into(), "image/png".into());
    pending.submitted(
        "screenshot".into(),
        PromptMode::Normal,
        "inspect this",
        &[image],
    );
    assert!(
        pending
            .observe(&resized_screenshot("message_end", "unrelated suffix"))
            .is_none()
    );
    let mut event = resized_screenshot("message_end", RESIZE_NOTE);
    event["message"]["content"].as_array_mut().unwrap().pop();
    assert!(pending.observe(&event).is_none());
    assert_eq!(pending.0.len(), 1);
}
