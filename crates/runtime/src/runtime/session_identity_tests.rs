use super::*;
use crate::agents::Backend;

fn model(id: &str, reasoning: bool, efforts: Option<&[&str]>) -> Model {
    Model {
        adapter_data: None,
        id: id.into(),
        name: id.into(),
        provider: "provider".into(),
        context_window: 0,
        reasoning,
        resolved_model: None,
        service_tiers: Vec::new(),
        access_modes: None,
        efforts: efforts.map(|efforts| efforts.iter().map(|effort| (*effort).into()).collect()),
    }
}

#[test]
fn profile_defaults_and_catalogs_do_not_cross_between_same_backend() {
    let project = std::path::PathBuf::from("/project");
    let mut store = HarnessConfigurationStore::default();
    let base = model("base", false, None);
    let alternate = model("alternate", false, None);
    store.set_model(Backend::Codex, base.clone());
    store.set_model_for(Backend::Codex, Some("codex2"), alternate.clone());
    store.set_catalog(
        Backend::Codex,
        project.clone(),
        crate::agents::ConfigurationCatalog {
            models: vec![base.clone()],
            ..Default::default()
        },
    );
    store.set_catalog_for_profile(
        Backend::Codex,
        Some("codex2".into()),
        project.clone(),
        crate::agents::ConfigurationCatalog {
            models: vec![alternate.clone()],
            ..Default::default()
        },
    );
    assert_eq!(store.model_for(Backend::Codex, None), Some(&base));
    assert_eq!(
        store.model_for(Backend::Codex, Some("codex2")),
        Some(&alternate)
    );
    let mut snapshot = RuntimeSnapshot {
        harness: Some(Backend::Codex),
        profile_id: Some("codex2".into()),
        project,
        ..Default::default()
    };
    store.refresh_snapshot_catalog(&mut snapshot);
    assert_eq!(snapshot.models, vec![alternate]);
    let mut restored = HarnessConfigurationStore::default();
    restored.restore(store.cached());
    assert_eq!(restored.model_for(Backend::Codex, None), Some(&base));
    assert_eq!(
        restored.model_for(Backend::Codex, Some("codex2")),
        snapshot.models.first()
    );
}

#[test]
fn available_thinking_levels_follow_the_selected_model() {
    let selected = model("selected", true, Some(&["low", "medium"]));
    let snapshot = RuntimeSnapshot {
        prefill_model: Some(selected.clone()),
        models: vec![selected, model("other", true, Some(&["high", "xhigh"]))],
        thinking_levels: vec!["low".into(), "medium".into(), "high".into(), "xhigh".into()],
        ..RuntimeSnapshot::default()
    };

    assert_eq!(snapshot.available_thinking_levels(), ["low", "medium"]);
}

#[test]
fn pending_cursor_choice_stays_visible_over_saved_startup_state() {
    let saved = model("saved", false, None);
    let mut chosen = model("chosen", false, None);
    chosen.service_tiers = vec!["standard".into(), "priority".into()];
    let mut snapshot = RuntimeSnapshot {
        harness: Some(Backend::Cursor),
        prefill_model: Some(chosen.clone()),
        pending_initial_model: true,
        prefill_service_tier: Some("priority".into()),
        pending_initial_service_tier: true,
        session: Some(
            serde_json::from_value(serde_json::json!({
                "model": saved, "serviceTier":"standard",
                "serviceTiers":["standard", "priority"],
                "isStreaming": false, "isCompacting": false,
                "sessionId":"new-session", "autoCompactionEnabled": true,
                "messageCount": 0, "pendingMessageCount": 0
            }))
            .expect("decode startup state"),
        ),
        models: vec![chosen.clone()],
        ..RuntimeSnapshot::default()
    };
    assert_eq!(snapshot.session_identity().model, Some(&chosen));
    assert_eq!(snapshot.selected_service_tier(), Some("priority"));
    assert_eq!(snapshot.available_service_tiers(), ["standard", "priority"]);

    let mut store = HarnessConfigurationStore::default();
    store.set_model(Backend::Cursor, chosen.clone());
    assert!(!store.reconcile_snapshot(&mut snapshot, true));
    assert_eq!(store.model(Backend::Cursor), Some(&chosen));

    snapshot.pending_initial_model = false;
    snapshot.pending_initial_service_tier = false;
    assert_eq!(
        snapshot
            .session_identity()
            .model
            .map(|model| model.id.as_str()),
        Some("saved")
    );
    assert_eq!(snapshot.selected_service_tier(), Some("standard"));
}

#[test]
fn new_draft_uses_default_model_tiers_until_a_model_is_selected() {
    for (harness, tier) in [
        (Backend::Cursor, "priority"),
        (Backend::Codex, "fast"),
        (Backend::Claude, "fast"),
    ] {
        let mut default = model("default", false, None);
        default.service_tiers = vec!["standard".into(), tier.into()];
        let draft = RuntimeSnapshot {
            harness: Some(harness),
            models: vec![default, model("plain", false, None)],
            ..RuntimeSnapshot::default()
        };
        assert_eq!(draft.available_service_tiers(), ["standard", tier]);

        let plain = RuntimeSnapshot {
            prefill_model: Some(draft.models[1].clone()),
            ..draft
        };
        let expected: &[&str] = if harness == Backend::Cursor {
            &[]
        } else {
            &["standard"]
        };
        assert_eq!(plain.available_service_tiers(), expected);
    }
}

#[test]
fn available_thinking_levels_use_the_first_model_for_a_new_draft() {
    let snapshot = RuntimeSnapshot {
        models: vec![model("default", true, Some(&["minimal", "low"]))],
        thinking_levels: vec!["minimal".into(), "low".into(), "high".into()],
        ..RuntimeSnapshot::default()
    };

    assert_eq!(snapshot.available_thinking_levels(), ["minimal", "low"]);
}

#[test]
fn cached_catalog_replaces_a_resident_loading_or_stale_snapshot() {
    let mut store = HarnessConfigurationStore::default();
    let mut snapshot = RuntimeSnapshot {
        harness: Some(Backend::Cursor),
        project: PathBuf::from("/project"),
        ..RuntimeSnapshot::default()
    };
    let loaded = model("loaded", false, None);
    store.set_catalog(
        snapshot.harness.expect("snapshot backend"),
        snapshot.project.clone(),
        crate::agents::ConfigurationCatalog {
            default_model: None,
            models: vec![loaded.clone()],
            efforts: vec![],
            sandbox_adapter: None,
        },
    );
    store.refresh_snapshot_catalog(&mut snapshot);
    assert_eq!(snapshot.models, vec![loaded.clone()]);
    assert_eq!(snapshot.configuration_status, ConfigurationStatus::Loaded);
    snapshot.models = vec![model("stale", false, None)];
    store.refresh_snapshot_catalog(&mut snapshot);
    assert_eq!(snapshot.models, vec![loaded]);
    snapshot.harness = Some(Backend::Pi);
    snapshot.models.clear();
    store.refresh_snapshot_catalog(&mut snapshot);
    assert!(snapshot.models.is_empty());
}

#[test]
fn pi_catalog_capability_reaches_a_model_less_draft() {
    use crate::agents::HarnessAccessMode::{Full, Sandboxed};

    let project = PathBuf::from("/project");
    let mut store = HarnessConfigurationStore::default();
    store.set_catalog(
        Backend::Pi,
        project.clone(),
        crate::agents::ConfigurationCatalog {
            default_model: None,
            models: vec![],
            efforts: vec!["off".into()],
            sandbox_adapter: Some("pi-nono".into()),
        },
    );
    assert!(store.catalog_command(Some(Backend::Pi), &project).is_some());

    let mut snapshot = RuntimeSnapshot {
        harness: Some(Backend::Pi),
        project,
        ..RuntimeSnapshot::default()
    };
    store.refresh_snapshot_catalog(&mut snapshot);

    assert_eq!(snapshot.sandbox_adapter.as_deref(), Some("pi-nono"));
    assert_eq!(snapshot.available_access_modes(), [Sandboxed, Full]);
}

#[test]
fn available_thinking_levels_keep_legacy_global_catalogs() {
    let snapshot = RuntimeSnapshot {
        prefill_model: Some(model("legacy", true, None)),
        thinking_levels: vec!["off".into(), "high".into()],
        ..RuntimeSnapshot::default()
    };

    assert_eq!(snapshot.available_thinking_levels(), ["off", "high"]);
}

#[test]
fn known_empty_model_efforts_do_not_fall_back_to_other_models() {
    let snapshot = RuntimeSnapshot {
        prefill_model: Some(model("fixed", true, Some(&[]))),
        thinking_levels: vec!["low".into(), "high".into()],
        ..RuntimeSnapshot::default()
    };

    assert!(snapshot.available_thinking_levels().is_empty());
}

#[test]
fn non_reasoning_models_have_no_effort_choices() {
    let snapshot = RuntimeSnapshot {
        prefill_model: Some(model("plain", false, None)),
        thinking_levels: vec!["off".into(), "high".into()],
        ..RuntimeSnapshot::default()
    };

    assert!(snapshot.available_thinking_levels().is_empty());
}

#[test]
fn session_default_is_not_replaced_by_stale_draft_effort() {
    let snapshot = RuntimeSnapshot {
        harness: Some(Backend::OpenCode),
        prefill_thinking_level: Some("high".into()),
        session: Some(
            serde_json::from_value(serde_json::json!({
                "isStreaming": false, "isCompacting": false, "sessionId": "ses_default",
                "autoCompactionEnabled": false, "messageCount": 0, "pendingMessageCount": 0
            }))
            .expect("decode fixture model"),
        ),
        ..Default::default()
    };
    assert_eq!(snapshot.session_identity().effort, None);
}

#[test]
fn cleared_default_stays_unset_after_configuration_restore() {
    let mut store = HarnessConfigurationStore::default();
    store.set_model(
        Some(Backend::OpenCode),
        model("astra", true, Some(&["low", "high"])),
    );
    store.set_effort(Some(Backend::OpenCode), "high".into());
    assert!(store.reset_effort(Some(Backend::OpenCode)));
    assert!(!store.reset_effort(Some(Backend::OpenCode)));
    let mut restored = HarnessConfigurationStore::default();
    restored.restore(store.cached());
    let mut draft = RuntimeSnapshot {
        harness: Some(Backend::OpenCode),
        ..Default::default()
    };
    restored.reconcile_snapshot(&mut draft, true);
    assert_eq!(draft.session_identity().effort, None);
    assert_eq!(
        draft.session_identity().model.expect("draft model").id,
        "astra"
    );
}

#[test]
fn selecting_model_replaces_an_unsupported_cached_effort_with_the_nearest_level() {
    let mut defaults = HarnessConfigurationStore::default();
    assert!(defaults.set_effort(Some(Backend::Pi), "high".into()));
    assert!(defaults.set_model(
        Some(Backend::Pi),
        model("limited", true, Some(&["off", "low", "medium"])),
    ));

    let mut draft = RuntimeSnapshot {
        harness: Some(Backend::Pi),
        ..RuntimeSnapshot::default()
    };
    defaults.reconcile_snapshot(&mut draft, true);

    assert_eq!(draft.prefill_thinking_level.as_deref(), Some("medium"));
}

#[test]
fn unsupported_reasoning_is_not_restored_or_cached() {
    let mut defaults = HarnessConfigurationStore::default();
    assert!(
        serde_json::from_value::<farcaster_storage::CachedSessionControlDefaults>(
            serde_json::json!({"harness":"unknown","model":null,"effort":"off"})
        )
        .is_err()
    );
    assert_eq!(defaults.effort(None), None);
    assert!(!defaults.set_effort(None, "high".into()));

    let mut ready = RuntimeSnapshot {
        harness: None,
        session: Some(
            serde_json::from_value(serde_json::json!({
                "thinkingLevel": "off",
                "isStreaming": false,
                "isCompacting": false,
                "sessionId": "cursor-session",
                "autoCompactionEnabled": false,
                "messageCount": 0,
                "pendingMessageCount": 0
            }))
            .expect("session state"),
        ),
        ..RuntimeSnapshot::default()
    };
    defaults.reconcile_snapshot(&mut ready, true);
    assert_eq!(defaults.effort(None), None);
    assert!(defaults.cached().is_empty());

    let mut draft = RuntimeSnapshot {
        harness: None,
        ..RuntimeSnapshot::default()
    };
    defaults.reconcile_snapshot(&mut draft, true);
    assert_eq!(draft.prefill_thinking_level, None);
}

#[test]
fn cached_defaults_restore_across_projects_per_harness() {
    let selected = model("selected", true, Some(&["low", "high"]));
    let mut defaults = HarnessConfigurationStore::default();
    assert!(defaults.set_model(Some(Backend::Codex), selected.clone()));
    assert!(defaults.set_effort(Some(Backend::Codex), "high".into()));
    assert!(defaults.set_access_mode(Some(Backend::Codex), crate::agents::HarnessAccessMode::Full));

    let mut restarted = HarnessConfigurationStore::default();
    restarted.restore(defaults.cached());
    let mut draft = RuntimeSnapshot {
        harness: Some(Backend::Codex),
        project: PathBuf::from("/another-project"),
        ..RuntimeSnapshot::default()
    };
    restarted.reconcile_snapshot(&mut draft, true);

    assert_eq!(draft.prefill_model, Some(selected));
    assert_eq!(draft.prefill_thinking_level.as_deref(), Some("high"));
    assert_eq!(
        restarted.access_mode(Some(Backend::Codex)),
        Some(crate::agents::HarnessAccessMode::Full)
    );

    let mut other_harness = RuntimeSnapshot {
        harness: Some(Backend::Pi),
        project: PathBuf::from("/another-project"),
        ..RuntimeSnapshot::default()
    };
    restarted.reconcile_snapshot(&mut other_harness, true);
    assert_eq!(other_harness.prefill_model, None);
    assert_eq!(other_harness.prefill_thinking_level, None);
}

#[test]
fn available_access_modes_use_fresh_catalog_support_for_selected_model() {
    use crate::agents::HarnessAccessMode::{Auto, Full, Sandboxed};
    for catalog_id in ["selected", "alias"] {
        let selected = model("selected", false, None);
        let mut supported = model(catalog_id, false, None);
        supported.resolved_model = Some(selected.id.clone());
        supported.access_modes = Some(vec![Sandboxed, Auto, Full]);
        let mut snapshot = RuntimeSnapshot {
            harness: Some(Backend::Claude),
            prefill_model: Some(selected),
            models: vec![supported],
            ..RuntimeSnapshot::default()
        };
        assert_eq!(snapshot.available_access_modes(), [Sandboxed, Auto, Full]);
        snapshot.models[0].access_modes = Some(vec![Sandboxed, Full]);
        assert_eq!(snapshot.available_access_modes(), [Sandboxed, Full]);
        snapshot.models.clear();
        assert_eq!(snapshot.available_access_modes(), [Sandboxed, Full]);
    }
}

#[test]
fn drafts_use_backend_fallback_tiers_without_a_fast_default_model() {
    for harness in Backend::ALL {
        let draft = RuntimeSnapshot {
            harness: Some(harness),
            models: vec![model("plain", false, None)],
            ..RuntimeSnapshot::default()
        };
        let expected: &[&str] = match harness {
            Backend::Codex | Backend::Claude => &["standard"],
            Backend::Pi | Backend::Cursor | Backend::OpenCode | Backend::Antigravity => &[],
        };
        assert_eq!(draft.available_service_tiers(), expected, "{harness}");
    }
    assert!(
        RuntimeSnapshot::default()
            .available_service_tiers()
            .is_empty()
    );
}
