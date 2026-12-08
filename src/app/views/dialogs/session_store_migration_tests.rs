use std::path::PathBuf;

use crate::{
    agents::{Backend, SessionStoreMigrationPreview, SessionStoreMigrationReport},
    app::{session::store_migration::SessionStoreMigrationPhase, workspace::SettingsTab},
    runtime::RuntimeCommand,
};

fn sample_preview() -> SessionStoreMigrationPreview {
    SessionStoreMigrationPreview {
        backend: Backend::Antigravity,
        migration_id: "antigravity-app-data-dir-v1",
        source_dir: PathBuf::from("/Users/test/.gemini/antigravity-acp"),
        target_dir: PathBuf::from("/Users/test/.gemini/antigravity-cli"),
        source_sessions: 12,
        target_sessions_before: 5,
        copyable_sessions: 10,
        already_present_sessions: 2,
    }
}

#[test]
fn session_count_formats_singular_and_plural() {
    assert_eq!(super::session_count(0), "0 sessions");
    assert_eq!(super::session_count(1), "1 session");
    assert_eq!(super::session_count(12), "12 sessions");
}

#[gpui::test]
fn migration_dialog_renders_preview_blocks_close_while_copying_and_shows_after_counts(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::migration_dialog_renders_preview_blocks_close_while_copying_and_shows_after_counts"
        ),
        cx,
        |cx, app, runtime, _| {
            let preview = sample_preview();
            // Startup discovery opens preview dialog without auto-copying
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.apply_discovered_store_migrations(vec![preview.clone()], window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_some());
            cx.update(|_, cx| {
                assert!(matches!(
                    app.read(cx)
                        .sessions
                        .store_migration
                        .as_ref()
                        .expect("open migration dialog")
                        .phase,
                    SessionStoreMigrationPhase::Preview
                ));
            });

            // While copying, Escape / close must not dismiss the modal
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.sessions
                        .store_migration
                        .as_mut()
                        .expect("open migration dialog")
                        .phase = SessionStoreMigrationPhase::Copying;
                    app.close_session_store_migration(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_some());

            // Drain any startup commands before checking post-copy refresh
            while runtime.try_recv_command().is_some() {}

            // Completing copy transitions to Completed report and refreshes sessions
            let report = SessionStoreMigrationReport {
                backend: Backend::Antigravity,
                migration_id: preview.migration_id,
                source_dir: preview.source_dir.clone(),
                target_dir: preview.target_dir.clone(),
                source_sessions: 12,
                target_sessions_before: 5,
                target_sessions_after: 15,
                copied_sessions: 10,
                skipped_existing_sessions: 2,
                failed_sessions: Vec::new(),
            };
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.finish_session_store_migration(Ok(report.clone()), Vec::new(), cx);
                });
                window.draw(cx).clear(cx);
            });
            let mut refreshed = false;
            while let Some(command) = runtime.try_recv_command() {
                if matches!(command, RuntimeCommand::RefreshSessions) {
                    refreshed = true;
                }
            }
            assert!(refreshed, "successful copy must refresh sessions");
            assert!(cx.debug_bounds("session-store-migration-dialog").is_some());

            // Done closes the dialog
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.close_session_store_migration(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_none());
        },
    );
}

#[gpui::test]
fn dismissing_migration_suppresses_startup_prompt_but_remains_accessible_in_settings(
    cx: &mut gpui::TestAppContext,
) {
    crate::app::test_support::with_offline_app(
        concat!(
            module_path!(),
            "::dismissing_migration_suppresses_startup_prompt_but_remains_accessible_in_settings"
        ),
        cx,
        |cx, app, _, _| {
            let preview = sample_preview();
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.apply_discovered_store_migrations(vec![preview.clone()], window, cx);
                    app.dismiss_session_store_migration(window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_none());
            assert!(
                crate::app::persistence::open()
                    .expect("open state store")
                    .load_dismissed_session_store_migrations()
                    .expect("load dismissed")
                    .contains(preview.migration_id)
            );

            // Re-running startup discovery must NOT reopen the dismissed prompt
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.apply_discovered_store_migrations(vec![preview.clone()], window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_none());

            // Opening Settings -> Connections and triggering migration still works
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_settings(window, cx);
                    app.settings.tab = SettingsTab::Connections;
                });
                window.draw(cx).clear(cx);
            });
            cx.update(|window, cx| {
                app.update(cx, |app, cx| {
                    app.open_session_store_migration_from_settings(preview.clone(), window, cx);
                });
                window.draw(cx).clear(cx);
            });
            assert!(cx.debug_bounds("session-store-migration-dialog").is_some());
        },
    );
}
