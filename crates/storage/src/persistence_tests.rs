use crate::agents::Backend;
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{Arc, Barrier},
    thread,
    time::SystemTime,
};

use rusqlite::{Connection, params};
use tempfile::tempdir;

#[cfg(unix)]
use std::os::unix::fs::symlink;

use crate::{
    CachedConfigurationCatalog, CachedSessionControlDefaults, ComposerRecord, PanelLayout,
    StateStore, WindowPlacement, WindowState,
    agents::ConfigurationCatalog,
    projects::{self, Registry},
    protocol::{Model, PromptImage, PromptMode},
    sessions::{self, DraftSession, SessionImport, SessionSummary, UsageSummary},
};

#[test]
fn same_native_session_id_in_two_profiles_keeps_two_rows() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("profiles.sqlite3"))?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let profile = "7d0916b8-6b90-4dbc-8d87-c5371169d0a2";
    let imported = [
        temp.path().join("locators/codex-cli/same"),
        temp.path()
            .join(format!("locators/profiles/{profile}/codex-cli/same")),
    ]
    .into_iter()
    .map(|path| {
        SessionSummary::import(SessionImport {
            id: "same".into(),
            harness: Backend::Codex,
            path,
            project: project.clone(),
            title: "same".into(),
            first_user_message: String::new(),
            timestamp: String::new(),
            parent_session: None,
            forked_from: None,
            modified: SystemTime::now(),
            message_count: 0,
            usage: UsageSummary::default(),
            archived: false,
            is_running: false,
            search: String::new(),
        })
    })
    .collect::<Vec<_>>();
    store.index_sessions(&imported, false)?;
    assert_eq!(store.cached_sessions("")?.len(), 2);
    let mut ids = store.with_connection(|db| {
        db.prepare("SELECT profile_id FROM sessions WHERE backend_id='same' ORDER BY profile_id")
            .unwrap()
            .query_map([], |row| row.get::<_, Option<String>>(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    });
    ids.sort();
    assert_eq!(ids, vec![None, Some(profile.into())]);
    Ok(())
}

#[test]
fn harness_profiles_and_preference_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("profiles.sqlite3");
    let profile = crate::agents::HarnessProfile {
        id: "7d0916b8-6b90-4dbc-8d87-c5371169d0a2".into(),
        name: "codex2".into(),
        backend: Backend::Codex,
        executable: "codex2".into(),
        data_directory: Some(temp.path().join("codex2")),
    };
    let store = StateStore::open_at(&database)?;
    store.save_harness_profiles(std::slice::from_ref(&profile))?;
    store.save_preferred_profile_id(Some(&profile.id))?;
    assert!(
        store
            .save_harness_profiles(&[profile.clone(), profile.clone()])
            .is_err()
    );
    drop(store);
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_harness_profiles()?, vec![profile.clone()]);
    assert_eq!(store.load_preferred_profile_id()?, Some(profile.id));
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn session_from_cached(
    id: String,
    path: PathBuf,
    project: PathBuf,
    title: String,
    first_user_message: String,
    timestamp: String,
    parent_session: Option<String>,
    modified: SystemTime,
    message_count: usize,
    usage: UsageSummary,
    archived: bool,
    is_running: bool,
    search: String,
) -> SessionSummary {
    SessionSummary::from_cached_for_harness(
        id,
        Backend::Pi,
        path,
        project,
        title,
        first_user_message,
        timestamp,
        parent_session,
        modified,
        message_count,
        usage,
        archived,
        is_running,
        search,
    )
}

#[test]
fn preferred_harness_survives_reopen_and_overrides_session_history()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    assert_eq!(store.load_preferred_harness(temp.path())?, None);

    let mut draft = DraftSession::new(
        Some(Backend::Codex),
        "main".into(),
        0,
        temp.path().to_path_buf(),
        1,
    );
    draft.submitted = true;
    store.allocate_app_session_id(&draft)?;
    let empty = DraftSession::new(
        Some(Backend::Pi),
        "empty".into(),
        0,
        temp.path().to_path_buf(),
        2,
    );
    store.allocate_app_session_id(&empty)?;
    assert_eq!(
        store.load_preferred_harness(temp.path())?,
        Some(Backend::Codex)
    );
    drop(store);

    let connection = Connection::open(&database)?;
    connection.execute(
        "UPDATE projects SET path=?1",
        [temp.path().to_string_lossy()],
    )?;
    drop(connection);
    assert_eq!(
        StateStore::open_at(&database)?.load_preferred_harness(temp.path())?,
        Some(Backend::Codex)
    );

    for harness in [Backend::OpenCode, Backend::Codex] {
        StateStore::open_at(&database)?.save_preferred_harness(harness)?;
        assert_eq!(
            StateStore::open_at(&database)?.load_preferred_harness(temp.path())?,
            Some(harness)
        );
    }
    Ok(())
}

#[test]
fn empty_backend_preference_is_an_error() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("state.sqlite3");
    let store = StateStore::open_at(&database)?;
    Connection::open(&database)?.execute(
        "INSERT INTO meta(key, value) VALUES('preferred_harness', '')",
        [],
    )?;
    assert!(store.load_preferred_harness(temp.path()).is_err());
    Ok(())
}

#[test]
fn startup_draft_text_survives_quit_without_switching() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().canonicalize()?;
    let record = ComposerRecord {
        text_revision: Some("af6ad231-b52e-42ee-8f0d-e4bd23f65bf3".into()),
        target: "draft:startup".into(),
        text: "Unsent work before quitting".into(),
        cursor: 26,
        selection_start: 26,
        selection_end: 26,
        history: Default::default(),
        attachments: Vec::new(),
    };
    {
        let mut store = StateStore::open_at(&database)?;
        let mut registry = store.load_registry()?;
        registry.projects.push(project.clone());

        let mut draft = DraftSession::new(Some(Backend::Pi), "startup".into(), 0, project, 1);
        draft.app_session_id = store.allocate_app_session_id(&draft)?;
        registry.drafts.push(draft);
        store.save_registry(&registry)?;

        store.save_composer_session(&record)?;
    }

    let reopened = StateStore::open_at(&database)?;
    assert_eq!(reopened.load_composer_sessions()?, vec![record]);
    assert_eq!(reopened.load_registry()?.drafts.len(), 1);
    Ok(())
}

#[test]
fn window_placement_survives_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let placement = WindowPlacement {
        bounds: [-1800.0, 40.0, 1240.0, 820.0],
        display_uuid: Some("external-display".into()),
        display_origin: [-1920.0, 0.0],
        state: WindowState::Maximized,
    };

    StateStore::open_at(&database)?.save_window_placement(&placement)?;

    assert_eq!(
        StateStore::open_at(&database)?.load_window_placement()?,
        Some(placement)
    );
    Ok(())
}

#[test]
fn configuration_catalogs_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let cached = CachedConfigurationCatalog {
        harness: Backend::Codex,
        profile_id: None,
        project: temp.path().to_path_buf(),
        catalog: ConfigurationCatalog {
            default_model: None,
            models: vec![Model {
                adapter_data: None,
                id: "model".into(),
                name: "Model".into(),
                provider: "provider".into(),
                context_window: 200_000,
                reasoning: true,
                resolved_model: Some("concrete-model".into()),
                service_tiers: vec!["standard".into(), "priority".into()],
                access_modes: Some(vec![crate::agents::HarnessAccessMode::Auto]),
                efforts: Some(vec!["low".into(), "high".into()]),
            }],
            efforts: vec!["high".into()],
            sandbox_adapter: Some("catalog-adapter".into()),
        },
    };

    StateStore::open_at(&database)?.save_configuration_catalogs(std::slice::from_ref(&cached))?;
    let expected = CachedConfigurationCatalog {
        project: temp.path().canonicalize()?,
        ..cached
    };
    let stored: String = Connection::open(&database)?.query_row(
        "SELECT configuration_catalogs_json FROM ui_state WHERE id=1",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(
        serde_json::from_str::<Vec<CachedConfigurationCatalog>>(&stored)?,
        vec![expected.clone()]
    );

    assert_eq!(
        StateStore::open_at(&database)?.load_configuration_catalogs()?,
        vec![expected]
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn legacy_configuration_catalog_aliases_share_one_project_key()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    fs::create_dir(&project)?;
    symlink(&project, &alias)?;
    StateStore::open_at(&database)?;
    let catalog = |id: &str| ConfigurationCatalog {
        default_model: None,
        models: vec![Model {
            adapter_data: None,
            id: id.into(),
            name: id.into(),
            provider: "provider".into(),
            context_window: 0,
            reasoning: false,
            resolved_model: None,
            service_tiers: Vec::new(),
            access_modes: None,
            efforts: None,
        }],
        efforts: Vec::new(),
        sandbox_adapter: None,
    };
    let legacy = vec![
        CachedConfigurationCatalog {
            harness: Backend::Codex,
            profile_id: None,
            project: alias,
            catalog: catalog("old"),
        },
        CachedConfigurationCatalog {
            harness: Backend::Codex,
            profile_id: None,
            project: project.clone(),
            catalog: catalog("new"),
        },
    ];
    let connection = Connection::open(&database)?;
    connection.execute("INSERT OR IGNORE INTO ui_state(id) VALUES(1)", [])?;
    connection.execute(
        "UPDATE ui_state SET configuration_catalogs_json=?1 WHERE id=1",
        [serde_json::to_string(&legacy)?],
    )?;
    drop(connection);

    assert_eq!(
        StateStore::open_at(&database)?.load_configuration_catalogs()?,
        vec![CachedConfigurationCatalog {
            harness: Backend::Codex,
            profile_id: None,
            project: project.canonicalize()?,
            catalog: catalog("new"),
        }]
    );
    Ok(())
}

#[test]
fn session_control_defaults_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let cached = CachedSessionControlDefaults {
        harness: Backend::Codex,
        profile_id: None,
        model: Some(Model {
            adapter_data: None,
            id: "model".into(),
            name: "Model".into(),
            provider: "provider".into(),
            context_window: 200_000,
            reasoning: true,
            resolved_model: None,
            service_tiers: Vec::new(),
            access_modes: None,
            efforts: Some(vec!["low".into(), "high".into()]),
        }),
        effort: Some("high".into()),
        access_mode: Some(crate::agents::HarnessAccessMode::Full),
    };

    StateStore::open_at(&database)?.save_session_control_defaults(std::slice::from_ref(&cached))?;

    assert_eq!(
        StateStore::open_at(&database)?.load_session_control_defaults()?,
        vec![cached]
    );
    Ok(())
}

#[test]
fn network_proxy_round_trips_and_clears() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_network_proxy()?, None);

    store.save_network_proxy(Some("http://proxy.example:8080"))?;
    assert_eq!(
        StateStore::open_at(&database)?
            .load_network_proxy()?
            .as_deref(),
        Some("http://proxy.example:8080")
    );

    store.save_network_proxy(None)?;
    assert_eq!(store.load_network_proxy()?, None);
    assert!(
        store
            .save_network_proxy(Some("socks5://proxy.example"))
            .is_err()
    );
    Ok(())
}

#[test]
fn theme_settings_round_trip_and_start_empty() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_theme_css()?, None);
    assert_eq!(store.load_active_theme()?, None);

    let css = "theme fixture";
    store.save_theme_settings(css, "Paper")?;
    let reopened = StateStore::open_at(&database)?;
    assert_eq!(reopened.load_theme_css()?.as_deref(), Some(css));
    assert_eq!(reopened.load_active_theme()?.as_deref(), Some("Paper"));
    Ok(())
}

#[test]
fn panel_layout_survives_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_panel_layout()?, None);

    let layout = PanelLayout {
        session_rail_hidden: true,
        run_panel_hidden: true,
        archived_expanded: true,
        archived_height: Some(160.0),
        working_height: Some(280.0),
    };
    store.save_panel_layout(&layout)?;
    assert_eq!(
        StateStore::open_at(&database)?.load_panel_layout()?,
        Some(layout)
    );

    store.save_panel_layout(&PanelLayout::default())?;
    assert_eq!(
        StateStore::open_at(&database)?.load_panel_layout()?,
        Some(PanelLayout::default())
    );
    Ok(())
}

#[test]
fn application_settings_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert!(store.load_builtin_mcp_enabled()?);
    assert!(!store.load_expand_transcript_folders()?);
    store.save_expand_transcript_folders(true)?;
    assert!(StateStore::open_at(&database)?.load_expand_transcript_folders()?);
    store.save_expand_transcript_folders(false)?;
    assert!(!StateStore::open_at(&database)?.load_expand_transcript_folders()?);

    store.save_network_proxy(Some("http://proxy.example:8080"))?;
    store.save_builtin_mcp_enabled(false)?;
    assert_eq!(
        StateStore::open_at(&database)?
            .load_network_proxy()?
            .as_deref(),
        Some("http://proxy.example:8080")
    );
    assert!(!StateStore::open_at(&database)?.load_builtin_mcp_enabled()?);
    Ok(())
}

#[test]
fn recent_schema_migrations_preserve_settings() -> Result<(), Box<dyn std::error::Error>> {
    for version in [12, 13] {
        check_schema_migration(version)?;
    }
    Ok(())
}

fn check_schema_migration(version: i64) -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("settings.sqlite3");
    let store = StateStore::open_at(&database)?;
    store.save_network_proxy(Some("http://proxy.example:8080"))?;
    store.save_builtin_mcp_enabled(false)?;
    drop(store);
    let connection = rusqlite::Connection::open(&database)?;
    if version == 12 {
        connection.execute_batch(
            "ALTER TABLE ui_state ADD COLUMN application_modifier TEXT;
         UPDATE ui_state SET application_modifier='alt';",
        )?;
    }
    connection.execute_batch("ALTER TABLE composer_sessions DROP COLUMN attachments_json;")?;
    connection.execute(
        "UPDATE meta SET value=?1 WHERE key='schema_version'",
        [version.to_string()],
    )?;
    drop(connection);

    let store = StateStore::open_at(&database)?;
    assert_eq!(
        store.load_network_proxy()?.as_deref(),
        Some("http://proxy.example:8080")
    );
    assert!(!store.load_builtin_mcp_enabled()?);
    let connection = rusqlite::Connection::open(&database)?;
    let has_modifier: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('ui_state') WHERE name='application_modifier')",
        [],
        |row| row.get(0),
    )?;
    assert!(!has_modifier);
    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    drop(store);
    StateStore::open_at(&database)?;
    Ok(())
}

#[test]
fn repository_backend_preferences_default_to_empty() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    assert!(store.load_repository_backend_preferences()?.is_empty());
    Ok(())
}

#[test]
fn repository_backend_preferences_round_trip_deterministically()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let alpha = temp.path().join("alpha");
    let zeta = temp.path().join("zeta");
    fs::create_dir(&alpha)?;
    fs::create_dir(&zeta)?;
    let preferences = BTreeMap::from([
        (zeta.canonicalize()?, "jj".to_owned()),
        (alpha.canonicalize()?, "git".to_owned()),
    ]);

    StateStore::open_at(&database)?.save_repository_backend_preferences(&preferences)?;

    assert_eq!(
        StateStore::open_at(&database)?.load_repository_backend_preferences()?,
        preferences
    );
    let stored = Connection::open(&database)?
        .prepare("SELECT path, repository_backend FROM projects WHERE repository_backend IS NOT NULL ORDER BY path")?
        .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    assert_eq!(
        stored,
        vec![
            (
                alpha.canonicalize()?.to_string_lossy().into_owned(),
                "git".into()
            ),
            (
                zeta.canonicalize()?.to_string_lossy().into_owned(),
                "jj".into()
            ),
        ]
    );

    fs::remove_dir_all(&alpha)?;
    StateStore::open_at(&database)?.save_repository_backend_preferences(&preferences)?;
    assert_eq!(
        StateStore::open_at(&database)?.load_repository_backend_preferences()?,
        preferences
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn legacy_repository_backend_aliases_prefer_the_active_project()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    fs::create_dir(&project)?;
    symlink(&project, &alias)?;
    StateStore::open_at(&database)?;
    let connection = Connection::open(&database)?;
    connection.execute(
        "INSERT INTO projects(path, added_ms, deleted_at, repository_backend)
         VALUES(?1, 1, 1, 'jj'), (?2, 2, NULL, 'git')",
        params![
            alias.to_string_lossy(),
            project.canonicalize()?.to_string_lossy()
        ],
    )?;
    drop(connection);

    assert_eq!(
        StateStore::open_at(&database)?.load_repository_backend_preferences()?,
        BTreeMap::from([(project.canonicalize()?, "git".to_owned())])
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn legacy_queued_prompt_project_alias_is_normalized_on_read()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    let session = temp.path().join("session.jsonl");
    fs::create_dir(&project)?;
    fs::write(&session, "{}")?;
    symlink(&project, &alias)?;
    let project = project.canonicalize()?;
    let session = session.canonicalize()?;
    let store = StateStore::open_at(&database)?;
    store.enqueue_prompt(
        &format!("session:{}", session.display()),
        Backend::Codex,
        &project,
        Some(&session),
        PromptMode::Normal,
        "resume",
        &[],
    )?;
    drop(store);
    let connection = Connection::open(&database)?;
    connection.execute(
        "UPDATE projects SET path=?1 WHERE path=?2",
        params![alias.to_string_lossy(), project.to_string_lossy()],
    )?;
    drop(connection);

    assert_eq!(
        StateStore::open_at(&database)?.queued_prompts()?[0].project,
        project
    );
    Ok(())
}

#[test]
fn repository_backend_preferences_reject_unknown_and_malformed_values()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let project = project.canonicalize()?;
    let store = StateStore::open_at(&database)?;
    let unknown = BTreeMap::from([(project.clone(), "svn".to_owned())]);
    let Err(error) = store.save_repository_backend_preferences(&unknown) else {
        return Err("unknown repository backend was accepted".into());
    };
    assert!(error.contains("unknown repository backend preference"));
    drop(store);

    let connection = Connection::open(&database)?;
    connection.execute(
        "INSERT INTO projects(path, added_ms, repository_backend) VALUES(?1, 1, 'not-a-backend')
         ON CONFLICT(path) DO UPDATE SET repository_backend='not-a-backend'",
        [project.to_string_lossy()],
    )?;
    drop(connection);
    let Err(error) = StateStore::open_at(&database)?.load_repository_backend_preferences() else {
        return Err("malformed repository backend preferences were accepted".into());
    };
    assert!(error.contains("unknown repository backend preference"));
    Ok(())
}

#[test]
fn legacy_pi_gpui_v7_state_import_restores_archives_once() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let session_path = temp.path().join("session.jsonl");
    fs::create_dir(&project)?;
    fs::write(&session_path, "{}")?;
    let project = project.canonicalize()?;
    let session_path = session_path.canonicalize()?;
    let session = session_from_cached(
        "session-one".into(),
        session_path.clone(),
        project,
        "title".into(),
        "hello".into(),
        "2026-08-15T00:00:00Z".into(),
        None,
        SystemTime::now(),
        1,
        UsageSummary::default(),
        false,
        false,
        "title hello".into(),
    );
    let legacy_path = temp.path().join("gui-state.sqlite3");
    let destination_path = temp.path().join("state.sqlite3");
    seed_legacy_database(&legacy_path, 7, &session.project)?;
    let legacy = Connection::open(&legacy_path)?;
    legacy.execute_batch(
        "CREATE TABLE projects(path TEXT PRIMARY KEY, added_ms INTEGER NOT NULL);
         CREATE TABLE composer_sessions(target TEXT PRIMARY KEY, text TEXT NOT NULL,
           cursor INTEGER NOT NULL, selection_start INTEGER NOT NULL, selection_end INTEGER NOT NULL,
           history_json TEXT NOT NULL, updated_ms INTEGER NOT NULL);"
    )?;
    legacy.execute(
        "INSERT INTO projects VALUES(?1, 1)",
        [session.project.to_string_lossy()],
    )?;
    legacy.execute(
        "INSERT INTO sessions VALUES(?1, 'session-one', ?2, 'title', 'hello', '', NULL,
          1, 0, 1, 0, 0, 0, 0, 0, 0, 'title hello', 1)",
        params![
            session_path.to_string_lossy(),
            session.project.to_string_lossy()
        ],
    )?;
    legacy.execute(
        "INSERT INTO composer_sessions VALUES(?1, 'legacy draft', 0, 0, 0, '[]', 1)",
        [format!("session:{}", session_path.display())],
    )?;
    drop(legacy);
    let mut destination = StateStore::open_at(&destination_path)?;
    destination.replace_sessions(std::slice::from_ref(&session))?;

    destination.import_legacy_pi_gpui_state(&legacy_path)?;

    assert!(destination.cached_sessions("")?[0].archived);
    assert_eq!(
        destination.load_composer_sessions()?[0].text,
        "legacy draft"
    );
    destination.set_session_archived(&session_path, false)?;
    destination.import_legacy_pi_gpui_state(&legacy_path)?;
    assert!(!destination.cached_sessions("")?[0].archived);
    Ok(())
}

#[test]
fn legacy_pi_gpui_recent_schema_import_preserves_drafts() -> Result<(), Box<dyn std::error::Error>>
{
    for version in 22..=crate::SCHEMA_VERSION {
        let temp = tempdir()?;
        let legacy_path = temp.path().join("gui-state.sqlite3");
        let legacy = Connection::open(&legacy_path)?;
        legacy.execute_batch(include_str!("schema.sql"))?;
        legacy.execute(
            "INSERT INTO meta(key, value) VALUES('schema_version', ?1)",
            [version.to_string()],
        )?;
        if version == 22 {
            legacy.execute_batch("DROP TABLE account_state;")?;
        }
        legacy.execute_batch(
            "INSERT INTO projects(id, path, added_ms) VALUES(1, '/project', 1);
             INSERT INTO sessions(id, project_id, harness, locator, modified_ms, archived_at, created_ms)
               VALUES(1, 1, 'pi', '/session.jsonl', 1, 1, 1);
             INSERT INTO composer_sessions(session_id, text, cursor, selection_start, selection_end, history_json, updated_ms)
               VALUES(1, 'legacy draft', 12, 12, 12, '[]', 1);",
        )?;
        drop(legacy);

        let mut destination = StateStore::open_at(&temp.path().join("state.sqlite3"))?;
        destination.import_legacy_pi_gpui_state(&legacy_path)?;
        assert!(destination.cached_sessions("")?[0].archived);
        assert_eq!(
            destination.load_composer_sessions()?[0].text,
            "legacy draft"
        );
    }
    Ok(())
}

#[test]
fn registry_composer_and_outbox_survive_reopen() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let removed_project = temp.path().join("removed-project");
    fs::create_dir(&project)?;
    fs::create_dir(&removed_project)?;
    let database = temp.path().join("state/gui.sqlite3");
    let session_path = temp.path().join("submitted-session.jsonl");
    let catalog_session_path = temp.path().join("session.jsonl");
    fs::write(&session_path, "{}")?;
    let draft = DraftSession {
        id: "draft-one".into(),
        app_session_id: 1,
        harness: Some(Backend::Pi),
        profile_id: None,
        project: project.clone(),
        created_ms: 7,
        submitted: true,
        session_path: Some(session_path.clone()),
        title: Some("Provisional title".into()),
        archived: false,
    };
    {
        let mut store = StateStore::open_at(&database)?;
        store.save_registry(&Registry {
            projects: vec![project.clone()],
            excluded_projects: vec![removed_project.canonicalize()?],
            drafts: vec![draft.clone()],
        })?;
        store.save_app_session_order(&[7, 3, 1])?;
        store.enqueue_prompt_with_presentation(
            "draft:draft-one",
            Backend::Pi,
            &project,
            None,
            PromptMode::Normal,
            "expanded prompt",
            Some("$commit hello"),
            Some("expanded prompt"),
            &[PromptImage::new("aGVsbG8=".into(), "image/png".into())],
        )?;
        store.save_composer_session(&ComposerRecord {
            text_revision: None,
            target: "draft:draft-one".into(),
            text: "draft text".into(),
            cursor: 6,
            selection_start: 2,
            selection_end: 6,
            history: vec!["new".into(), "old".into()].into(),
            attachments: Vec::new(),
        })?;
        fs::write(&catalog_session_path, "{}")?;
        store.replace_sessions(&[session_from_cached(
            "session-one".into(),
            catalog_session_path.canonicalize()?,
            project.canonicalize()?,
            "literal_100%".into(),
            "hello".into(),
            "2026-08-15T00:00:00Z".into(),
            None,
            SystemTime::now(),
            1,
            UsageSummary::default(),
            false,
            true,
            "literal_100% hello".into(),
        )])?;
        store.set_session_archived(&catalog_session_path.canonicalize()?, false)?;
    }
    let mut store = StateStore::open_at(&database)?;
    let registry = store.load_registry()?;
    assert_eq!(
        registry.excluded_projects,
        vec![removed_project.canonicalize()?]
    );
    assert_eq!(
        registry.drafts,
        vec![DraftSession {
            project: project.canonicalize()?,
            session_path: Some(session_path.canonicalize()?),
            ..draft
        }]
    );
    assert_eq!(store.load_app_session_order()?, vec![7, 3, 1]);
    let queued = store.queued_prompts()?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].harness, Backend::Pi);
    assert_eq!(queued[0].message, "expanded prompt");
    assert_eq!(queued[0].display_message.as_deref(), Some("$commit hello"));
    assert_eq!(queued[0].invocation.as_deref(), Some("expanded prompt"));
    assert_eq!(
        queued[0]
            .images
            .clone()
            .into_iter()
            .map(PromptImage::into_inline)
            .collect::<Result<Vec<_>, _>>()?,
        vec![PromptImage::new("aGVsbG8=".into(), "image/png".into())]
    );
    assert_eq!(
        store.load_composer_sessions()?,
        vec![ComposerRecord {
            text_revision: None,
            target: format!("session:{}", session_path.canonicalize()?.display()),
            text: "draft text".into(),
            cursor: 6,
            selection_start: 2,
            selection_end: 6,
            history: vec!["new".into(), "old".into()].into(),
            attachments: Vec::new(),
        }]
    );
    assert_eq!(
        store
            .connection
            .query_row("SELECT history_json FROM composer_sessions", [], |row| {
                row.get::<_, String>(0)
            },)?,
        r#"["new","old"]"#,
    );
    assert_eq!(store.cached_sessions("literal_100%")?.len(), 1);
    assert!(!store.cached_sessions("")?[0].archived);
    store.set_session_archived(&catalog_session_path.canonicalize()?, true)?;
    assert!(store.cached_sessions("")?[0].archived);
    store.set_session_archived(&catalog_session_path.canonicalize()?, false)?;
    assert!(!store.cached_sessions("")?[0].archived);
    store.begin_prompt(queued[0].id)?;
    store.complete_delivered_prompt(
        queued[0].id,
        "draft:draft-one",
        Some(&session_path.canonicalize()?),
        "presentation-delivered",
        false,
    )?;
    assert!(store.queued_prompts()?.is_empty());
    assert_eq!(
        store.prompt_presentations(&session_path.canonicalize()?)?,
        vec![crate::agents::PromptPresentation {
            submission_id: Some("presentation-delivered".into()),
            resolved_message: "expanded prompt".into(),
            display_message: "$commit hello".into(),
            invocation: "expanded prompt".into(),
        }]
    );
    store.delete_composer_session("draft:draft-one")?;
    assert!(store.load_composer_sessions()?.is_empty());
    Ok(())
}

#[test]
fn application_session_ids_are_incremental_i64_values() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    let mut draft = DraftSession::new(
        Some(Backend::Codex),
        "first".into(),
        0,
        temp.path().to_path_buf(),
        1,
    );
    let first = store.allocate_app_session_id(&draft)?;
    draft.id = "second".into();
    let second = store.allocate_app_session_id(&draft)?;

    assert!(first > 0);
    assert_eq!(second, first + 1);
    let registry = store.load_registry()?;
    assert_eq!(registry.projects, vec![temp.path().canonicalize()?]);
    assert!(
        registry
            .drafts
            .iter()
            .all(|draft| draft.harness == Some(Backend::Codex))
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn project_aliases_share_one_registry_identity() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    fs::create_dir(&project)?;
    symlink(&project, &alias)?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.save_registry(&Registry {
        projects: vec![alias, project.clone()],
        excluded_projects: Vec::new(),
        drafts: Vec::new(),
    })?;

    assert_eq!(
        store.load_registry()?.projects,
        vec![project.canonicalize()?]
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn legacy_project_aliases_keep_one_visible_or_excluded_registry_entry()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let visible = temp.path().join("visible");
    let visible_alias = temp.path().join("visible-alias");
    let excluded = temp.path().join("excluded");
    let excluded_alias = temp.path().join("excluded-alias");
    fs::create_dir(&visible)?;
    fs::create_dir(&excluded)?;
    symlink(&visible, &visible_alias)?;
    symlink(&excluded, &excluded_alias)?;
    StateStore::open_at(&database)?;
    let connection = Connection::open(&database)?;
    connection.execute(
        "INSERT INTO projects(path, added_ms, deleted_at) VALUES
           (?1, 1, 1), (?2, 2, NULL), (?3, 3, 1), (?4, 4, 2)",
        params![
            visible_alias.to_string_lossy(),
            visible.canonicalize()?.to_string_lossy(),
            excluded_alias.to_string_lossy(),
            excluded.canonicalize()?.to_string_lossy(),
        ],
    )?;
    drop(connection);

    let registry = StateStore::open_at(&database)?.load_registry()?;
    assert_eq!(registry.projects, vec![visible.canonicalize()?]);
    assert_eq!(registry.excluded_projects, vec![excluded.canonicalize()?]);
    Ok(())
}

#[cfg(unix)]
#[test]
fn active_registry_projects_override_excluded_aliases() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    fs::create_dir(&project)?;
    symlink(&project, &alias)?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.save_registry(&Registry {
        projects: vec![project.clone()],
        excluded_projects: vec![alias],
        drafts: Vec::new(),
    })?;

    let registry = store.load_registry()?;
    assert_eq!(registry.projects, vec![project.canonicalize()?]);
    assert!(registry.excluded_projects.is_empty());
    Ok(())
}

#[cfg(unix)]
#[test]
fn composer_session_targets_resolve_file_aliases() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let session = temp.path().join("session.jsonl");
    let alias = temp.path().join("session-alias.jsonl");
    fs::create_dir(&project)?;
    fs::write(&session, "{}")?;
    symlink(&session, &alias)?;
    let summary = session_from_cached(
        "session".into(),
        session.canonicalize()?,
        project.canonicalize()?,
        "Session".into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        "session".into(),
    );
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    store.replace_sessions(&[summary])?;
    let target = format!("session:{}", alias.display());

    store.save_composer_session(&ComposerRecord {
        target: target.clone(),
        text: "draft".into(),
        ..ComposerRecord::default()
    })?;
    assert_eq!(
        store.load_composer_sessions()?,
        vec![ComposerRecord {
            target: format!("session:{}", session.canonicalize()?.display()),
            text: "draft".into(),
            ..ComposerRecord::default()
        }]
    );

    store.delete_composer_session(&target)?;
    assert!(store.load_composer_sessions()?.is_empty());
    Ok(())
}

#[test]
fn shared_locator_composers_survive_reopen_and_delete_independently()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let path = temp.path().canonicalize()?.join("shared.jsonl");
    let address = sessions::session_target(&path);
    let store = StateStore::open_at(&database)?;
    for harness in [Backend::Pi, Backend::Codex] {
        store.enqueue_prompt(
            &address,
            harness,
            temp.path(),
            None,
            PromptMode::Normal,
            "setup",
            &[],
        )?;
        let record = ComposerRecord {
            target: sessions::session_buffer(harness, &path),
            text: harness.to_string(),
            history: vec![format!("sent to {harness}")].into(),
            ..Default::default()
        };
        store.save_composer_session(&record)?;
    }
    drop(store);
    let store = StateStore::open_at(&database)?;
    let records = store.load_composer_sessions()?;
    assert_eq!(records.len(), 2);
    for harness in [Backend::Pi, Backend::Codex] {
        let key = sessions::session_buffer(harness, &path);
        let record = records.iter().find(|record| record.target == key).unwrap();
        assert_eq!(record.text, harness.to_string());
        assert_eq!(record.history.as_slice(), &[format!("sent to {harness}")]);
    }
    store.delete_composer_session(&sessions::session_buffer(Backend::Pi, &path))?;
    let remaining = store.load_composer_sessions()?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].text, Backend::Codex.as_str());
    Ok(())
}

#[test]
fn synthetic_session_targets_keep_lexical_identity() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let session = temp.path().join("synthetic/../session.jsonl");
    fs::create_dir(&project)?;
    assert!(!session.exists());
    let target = format!("session:{}", session.display());
    let expected_target = format!(
        "session:{}",
        crate::sessions::normalize_session_path(&session).display()
    );
    let store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.enqueue_prompt(
        &target,
        Backend::Codex,
        &project,
        None,
        PromptMode::Normal,
        "hello",
        &[],
    )?;
    assert_eq!(store.queued_prompts()?[0].target, expected_target);
    store.save_composer_session(&ComposerRecord {
        target,
        text: "draft".into(),
        ..ComposerRecord::default()
    })?;
    assert_eq!(store.load_composer_sessions()?[0].target, expected_target);
    Ok(())
}

#[test]
fn legacy_synthetic_session_locator_keeps_one_composer_and_queue_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().canonicalize()?;
    let raw_locator = temp.path().join("synthetic/../session.jsonl");
    let locator = crate::sessions::normalize_session_path(&raw_locator);
    let target = format!("session:{}", locator.display());
    StateStore::open_at(&database)?;
    let connection = Connection::open(&database)?;
    connection.execute(
        "INSERT INTO projects(path, added_ms) VALUES(?1, 1)",
        [project.to_string_lossy()],
    )?;
    let project_id = connection.last_insert_rowid();
    connection.execute(
        "INSERT INTO sessions(project_id, harness, locator, backend_id, modified_ms, created_ms)
         VALUES(?1, 'codex-cli', ?2, 'old-id', 1, 1)",
        params![project_id, raw_locator.to_string_lossy()],
    )?;
    let session_id = connection.last_insert_rowid();
    connection.execute(
        "INSERT INTO composer_sessions(
           session_id, text, cursor, selection_start, selection_end, history_json, updated_ms,
           attachments_json
         ) VALUES(?1, 'old', 0, 0, 0, '[]', 1, '[]')",
        [session_id],
    )?;
    connection.execute(
        "INSERT INTO outbox(session_id, mode, message, images_json, created_ms)
         VALUES(?1, 'normal', 'resume', '[]', 1)",
        [session_id],
    )?;
    drop(connection);
    let mut store = StateStore::open_at(&database)?;

    assert_eq!(store.load_composer_sessions()?[0].target, target);
    let queued = store.queued_prompts()?;
    assert_eq!(queued[0].target, target);
    assert_eq!(queued[0].session.as_deref(), Some(locator.as_path()));
    store.save_composer_session(&ComposerRecord {
        target: target.clone(),
        text: "new".into(),
        ..ComposerRecord::default()
    })?;
    store.enqueue_prompt(
        &target,
        Backend::Codex,
        &project,
        None,
        PromptMode::Normal,
        "resume again",
        &[],
    )?;
    store.replace_sessions(&[SessionSummary::from_cached_for_harness(
        "legacy".into(),
        Backend::Codex,
        locator.clone(),
        project,
        "Session".into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        String::new(),
    )])?;
    assert_eq!(store.cached_sessions("")?.len(), 1);
    assert_eq!(store.load_composer_sessions()?[0].text, "new");
    store.delete_composer_session(&target)?;
    assert!(store.load_composer_sessions()?.is_empty());
    Ok(())
}

#[test]
fn session_harness_survives_the_cache() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let session_path = temp.path().join("session.jsonl");
    fs::create_dir(&project)?;
    fs::write(&session_path, "{}")?;
    let mut session = session_from_cached(
        "session".into(),
        session_path,
        project,
        "Session".into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        String::new(),
    );
    session.harness = Backend::Codex;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.replace_sessions(&[session])?;

    assert_eq!(store.cached_sessions("")?[0].harness, Backend::Codex);
    Ok(())
}

#[test]
fn imported_sessions_are_active_while_recent_even_without_running_status()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let now = SystemTime::now();
    let summaries = [
        ("recent-running", now, true),
        ("recent-done", now, false),
        (
            "old-running",
            now - std::time::Duration::from_secs(4 * 60 * 60),
            true,
        ),
    ]
    .into_iter()
    .map(|(id, modified, is_running)| {
        let path = temp.path().join(format!("{id}.jsonl"));
        fs::write(&path, "{}")?;
        Ok::<_, std::io::Error>(session_from_cached(
            id.into(),
            path,
            project.clone(),
            id.into(),
            String::new(),
            String::new(),
            None,
            modified,
            0,
            UsageSummary::default(),
            false,
            is_running,
            id.into(),
        ))
    })
    .collect::<Result<Vec<_>, _>>()?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.replace_sessions(&summaries)?;

    let sessions = store.cached_sessions("")?;
    let archived = sessions
        .iter()
        .map(|session| (session.title.as_str(), session.archived))
        .collect::<std::collections::HashMap<_, _>>();
    assert!(!archived["recent-running"]);
    assert!(!archived["recent-done"]);
    assert!(!archived["old-running"]);
    Ok(())
}

#[test]
fn import_classification_is_not_reapplied_when_a_session_finishes()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    let path = temp.path().join("session.jsonl");
    fs::create_dir(&project)?;
    fs::write(&path, "{}")?;
    let summary = |is_running| {
        session_from_cached(
            "session".into(),
            path.clone(),
            project.clone(),
            "Session".into(),
            String::new(),
            String::new(),
            None,
            SystemTime::now(),
            0,
            UsageSummary::default(),
            false,
            is_running,
            String::new(),
        )
    };
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.replace_sessions(&[summary(true)])?;
    assert!(!store.cached_sessions("")?[0].archived);
    store.replace_sessions(&[summary(false)])?;

    assert!(!store.cached_sessions("")?[0].archived);
    Ok(())
}

#[test]
fn draft_harness_survives_project_saves() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let mut draft = DraftSession::new(Some(Backend::Pi), "draft".into(), 1, project.clone(), 1);
    assert!(draft.change_harness(Some(Backend::OpenCode)));
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    crate::sessions::save_draft(&mut store, &draft)?;
    projects::save_projects(
        &mut store,
        &projects::ProjectList {
            projects: vec![project],
            excluded_projects: Vec::new(),
        },
    )?;

    assert_eq!(
        crate::sessions::load_drafts(&store)?[0].harness,
        Some(Backend::OpenCode)
    );
    Ok(())
}

#[test]
fn archiving_a_submitted_chat_survives_the_registry_before_its_session_arrives()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let draft = DraftSession::new(Some(Backend::Pi), "draft".into(), 1, project.clone(), 1);
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    let registry = |draft: DraftSession| Registry {
        projects: vec![project.clone()],
        excluded_projects: Vec::new(),
        drafts: vec![draft],
    };

    store.save_registry(&registry(draft.clone()))?;
    assert!(!store.load_registry()?.drafts[0].archived);

    let mut archived = draft;
    assert!(!archived.set_archived(true));
    archived.submitted = true;
    assert!(archived.set_archived(true));
    store.save_registry(&registry(archived))?;
    assert!(store.load_registry()?.drafts[0].archived);

    let mut restored = store.load_registry()?.drafts.remove(0);
    assert!(restored.set_archived(false));
    store.save_registry(&registry(restored))?;
    assert!(!store.load_registry()?.drafts[0].archived);
    Ok(())
}

#[test]
fn prompt_completion_persists_draft_session_association_atomically()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let session = temp.path().join("session.jsonl");
    fs::write(&session, "{}")?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    store.save_registry(&Registry {
        projects: vec![project.clone()],
        excluded_projects: Vec::new(),
        drafts: vec![DraftSession {
            id: "pending".into(),
            app_session_id: 1,
            harness: Some(Backend::Pi),
            profile_id: None,
            project: project.clone(),
            created_ms: 1,
            submitted: false,
            session_path: None,
            title: None,
            archived: false,
        }],
    })?;
    let summary = session_from_cached(
        "pi-session".into(),
        session.canonicalize()?,
        project.canonicalize()?,
        "Session".into(),
        "hello".into(),
        "2026-08-15T00:00:00Z".into(),
        None,
        SystemTime::now(),
        1,
        UsageSummary::default(),
        false,
        false,
        "session hello".into(),
    );
    store.replace_sessions(std::slice::from_ref(&summary))?;
    assert_ne!(store.cached_sessions("")?[0].app_session_id, 1);
    store.save_composer_session(&ComposerRecord {
        target: "draft:pending".into(),
        text: "draft text".into(),
        ..ComposerRecord::default()
    })?;
    store.save_composer_session(&ComposerRecord {
        target: format!("session:{}", session.display()),
        text: "newer text".into(),
        ..ComposerRecord::default()
    })?;
    let connection = Connection::open(temp.path().join("gui.sqlite3"))?;
    connection.execute(
        "UPDATE composer_sessions SET updated_ms=CASE WHEN session_id=1 THEN 1 ELSE 2 END",
        [],
    )?;
    let outbox = store.enqueue_prompt(
        "draft:pending",
        Backend::Pi,
        &project,
        None,
        PromptMode::Normal,
        "hello",
        &[],
    )?;
    store.begin_prompt(outbox)?;
    store.complete_delivered_prompt(
        outbox,
        "draft:pending",
        Some(&session),
        "session-delivered",
        false,
    )?;

    assert!(store.queued_prompts()?.is_empty());
    let draft = &store.load_registry()?.drafts[0];
    assert!(draft.submitted);
    assert_eq!(draft.session_path, Some(session.canonicalize()?));
    assert_eq!(store.cached_sessions("")?[0].app_session_id, 1);
    assert_eq!(store.load_composer_sessions()?.len(), 1);
    assert_eq!(store.load_composer_sessions()?[0].text, "newer text");
    assert_eq!(store.load_drafts()?[0].app_session_id, 1);
    let projects = store.load_project_list()?;
    store.save_project_list(&projects)?;
    assert_eq!(store.load_drafts()?.len(), 1);

    store.remove_draft("pending")?;
    assert!(store.load_drafts()?.is_empty());
    assert_eq!(store.cached_sessions("")?[0].app_session_id, 1);
    assert_eq!(store.load_composer_sessions()?[0].text, "newer text");

    store.replace_sessions(&[summary])?;
    assert_eq!(store.cached_sessions("")?[0].app_session_id, 1);
    Ok(())
}

#[test]
fn partial_session_index_updates_do_not_delete_omitted_rows()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let paths = [temp.path().join("one.jsonl"), temp.path().join("two.jsonl")];
    for path in &paths {
        fs::write(path, "{}")?;
    }
    let summary = |id: &str, path: &std::path::Path| {
        session_from_cached(
            id.into(),
            path.canonicalize().expect("session path"),
            project.canonicalize().expect("project path"),
            id.into(),
            String::new(),
            String::new(),
            None,
            SystemTime::now(),
            0,
            UsageSummary::default(),
            false,
            false,
            id.into(),
        )
    };
    let sessions = [summary("one", &paths[0]), summary("two", &paths[1])];
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    store.replace_sessions(&sessions)?;
    store.index_sessions(&sessions[..1], false)?;

    assert_eq!(store.cached_sessions("")?.len(), 2);
    Ok(())
}

#[test]
fn schema_v1_migrates_to_current_with_defaults_and_outbox_preserved()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let database = temp.path().join("gui.sqlite3");
    seed_legacy_database(&database, 1, &project)?;

    let store = StateStore::open_at(&database)?;
    assert_eq!(
        store.load_registry()?.drafts,
        vec![DraftSession {
            id: "legacy-draft".into(),
            app_session_id: 1,
            harness: Some(Backend::Pi),
            profile_id: None,
            project: project.canonicalize()?,
            created_ms: 7,
            submitted: false,
            session_path: None,
            title: None,
            archived: false,
        }]
    );
    let queued = store.queued_prompts()?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message, "legacy prompt");
    assert_eq!(queued[0].display_message, None);
    assert_eq!(queued[0].invocation, None);
    assert!(queued[0].images.is_empty());
    drop(store);

    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    Ok(())
}

#[test]
fn schema_v2_migrates_to_current_with_defaults_and_outbox_preserved()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let database = temp.path().join("gui.sqlite3");
    seed_legacy_database(&database, 2, &project)?;

    let store = StateStore::open_at(&database)?;
    assert_eq!(
        store.load_registry()?.drafts,
        vec![DraftSession {
            id: "legacy-draft".into(),
            app_session_id: 1,
            harness: Some(Backend::Pi),
            profile_id: None,
            project: project.canonicalize()?,
            created_ms: 7,
            submitted: false,
            session_path: None,
            title: None,
            archived: false,
        }]
    );
    let queued = store.queued_prompts()?;
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].message, "legacy prompt");
    assert_eq!(queued[0].display_message, None);
    assert_eq!(queued[0].invocation, None);
    assert_eq!(
        queued[0].images,
        vec![PromptImage::new("aGVsbG8=".into(), "image/png".into())]
    );
    drop(store);

    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    Ok(())
}

#[test]
fn schema_v3_migrates_with_running_default_false_and_preserves_session_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let database = temp.path().join("gui.sqlite3");
    seed_legacy_database(&database, 2, &project)?;
    let connection = Connection::open(&database)?;
    connection.execute_batch(
        "ALTER TABLE drafts ADD COLUMN submitted INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE drafts ADD COLUMN session_path TEXT;",
    )?;
    let session_path = temp.path().canonicalize()?.join("v3-session.jsonl");
    connection.execute(
        "INSERT INTO sessions(
           path, id, project, title, first_user_message, timestamp, parent_session,
           modified_ms, file_size, message_count, input_tokens, output_tokens,
           cache_read_tokens, cache_write_tokens, total_tokens, cost_micros,
           search_text, settled_ms
         ) VALUES(
           ?1, 'v3-legacy', ?2, 'V3 Legacy', '', '2026-08-15T00:00:00Z', NULL,
           CAST(unixepoch('now') AS INTEGER) * 1000 + 86400000, 0, 1, 0, 0, 0, 0, 0,
           0, 'v3 legacy', NULL
         )",
        params![
            session_path.to_string_lossy(),
            project.canonicalize()?.to_string_lossy()
        ],
    )?;
    connection.execute_batch("UPDATE meta SET value='3' WHERE key='schema_version';")?;
    drop(connection);

    let store = StateStore::open_at(&database)?;
    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    let cached = store.cached_sessions("")?;
    assert_eq!(cached.len(), 1);
    assert_eq!(cached[0].id, "v3-legacy");
    assert_eq!(cached[0].title, "V3 Legacy");
    assert!(
        !cached[0].is_running,
        "missing is_running must default to false"
    );
    assert!(cached[0].archived);
    Ok(())
}

#[test]
fn schema_v4_migrates_with_a_writable_provisional_title_column()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let database = temp.path().join("gui.sqlite3");
    seed_legacy_database(&database, 2, &project)?;
    Connection::open(&database)?.execute_batch(
        "ALTER TABLE drafts ADD COLUMN submitted INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE drafts ADD COLUMN session_path TEXT;
         ALTER TABLE sessions ADD COLUMN is_running INTEGER NOT NULL DEFAULT 0;
         UPDATE meta SET value='4' WHERE key='schema_version';",
    )?;

    let mut store = StateStore::open_at(&database)?;
    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    assert_eq!(store.load_registry()?.drafts[0].title, None);
    let mut registry = store.load_registry()?;
    registry.drafts[0].title = Some("Migrated column".into());
    store.save_registry(&registry)?;
    drop(store);

    assert_eq!(
        StateStore::open_at(&database)?.load_registry()?.drafts[0].title,
        Some("Migrated column".into())
    );
    Ok(())
}

#[test]
fn schema_v5_migrates_existing_sessions_and_drafts_to_incremental_ids()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let database = temp.path().join("gui.sqlite3");
    seed_legacy_database(&database, 2, &project)?;
    let connection = Connection::open(&database)?;
    connection.execute_batch(
        "ALTER TABLE drafts ADD COLUMN submitted INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE drafts ADD COLUMN session_path TEXT;
         ALTER TABLE sessions ADD COLUMN is_running INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE drafts ADD COLUMN provisional_title TEXT;
         UPDATE meta SET value='5' WHERE key='schema_version';",
    )?;
    connection.execute(
        "INSERT INTO sessions(
           path, id, project, title, first_user_message, timestamp, parent_session,
           modified_ms, file_size, message_count, input_tokens, output_tokens,
           cache_read_tokens, cache_write_tokens, total_tokens, cost_micros,
           search_text, settled_ms, is_running
         ) VALUES(
           '/legacy-session.jsonl', 'pi-legacy', ?1, 'Legacy', '', '', NULL,
           1, 0, 0, 0, 0, 0, 0, 0, 0, 'legacy', NULL, 0
         )",
        [project.to_string_lossy()],
    )?;
    drop(connection);

    let store = StateStore::open_at(&database)?;
    let draft = &store.load_registry()?.drafts[0];
    let session = &store.cached_sessions("")?[0];

    assert!(draft.app_session_id > 0);
    assert!(session.app_session_id > 0);
    assert_ne!(draft.app_session_id, session.app_session_id);
    assert_eq!(session.harness, Backend::Pi);
    assert_eq!(database_schema_version(&database)?, crate::SCHEMA_VERSION);
    Ok(())
}

#[test]
fn relocating_session_paths_preserves_application_identity_and_composer_state()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let source_project = temp.path().join("source");
    let target_project = temp.path().join("target");
    fs::create_dir(&source_project)?;
    fs::create_dir(&target_project)?;
    let source = temp.path().join("source.jsonl");
    let target = temp.path().join("target.jsonl");
    fs::write(&source, "{}")?;
    let mut session = session_from_cached(
        "pi-id".into(),
        source.clone(),
        source_project.clone(),
        "Title".into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        "title".into(),
    );
    session.app_session_id = 42;
    let mut store = StateStore::open_at(&database)?;
    store.replace_sessions(std::slice::from_ref(&session))?;
    store.save_composer_session(&ComposerRecord {
        text_revision: None,
        target: format!("session:{}", source.display()),
        text: "draft".into(),
        cursor: 5,
        selection_start: 5,
        selection_end: 5,
        history: Default::default(),
        attachments: Vec::new(),
    })?;
    let original_id = store.cached_sessions("")?[0].app_session_id;
    store.relocate_session_paths(&[(source.clone(), target.clone())], &target_project)?;

    let relocated = store.cached_sessions("")?;
    assert_eq!(relocated.len(), 1);
    assert_eq!(relocated[0].app_session_id, original_id);
    assert_eq!(
        relocated[0].path,
        crate::sessions::normalize_session_path(&target)
    );
    assert_eq!(
        relocated[0].project,
        target_project.canonicalize().unwrap_or(target_project)
    );
    assert_eq!(store.load_composer_sessions()?[0].text, "draft");
    Ok(())
}

#[test]
fn deleting_session_state_removes_the_family_and_preserves_other_sessions()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let project = temp.path().join("project");
    let root = temp.path().join("root.jsonl");
    let child = temp.path().join("child.jsonl");
    let other = temp.path().join("other.jsonl");
    fs::create_dir(&project)?;
    let mut store = StateStore::open_at(&database)?;
    let mut sessions = Vec::new();
    for path in [&root, &child, &other] {
        fs::write(path, "{}")?;
        sessions.push(session_from_cached(
            path.file_stem()
                .expect("test operation should succeed")
                .to_string_lossy()
                .into_owned(),
            path.clone(),
            project.clone(),
            "Title".into(),
            String::new(),
            String::new(),
            None,
            SystemTime::now(),
            0,
            UsageSummary::default(),
            false,
            false,
            "title".into(),
        ));
    }
    store.replace_sessions(&sessions)?;
    for path in [&root, &child, &other] {
        store.save_composer_session(&ComposerRecord {
            text_revision: None,
            target: format!("session:{}", path.display()),
            text: "draft".into(),
            cursor: 5,
            selection_start: 5,
            selection_end: 5,
            history: Default::default(),
            attachments: Vec::new(),
        })?;
    }
    store.delete_session_state(&[root.clone(), child.clone()])?;

    let remaining = store.cached_sessions("")?;
    assert_eq!(remaining.len(), 1);
    assert_eq!(
        remaining[0].path,
        crate::sessions::normalize_session_path(&other)
    );
    let composers = store.load_composer_sessions()?;
    assert_eq!(composers.len(), 1);
    assert!(composers[0].target.contains("other.jsonl"));
    Ok(())
}

#[test]
fn submitted_draft_without_session_path_survives_reopen() -> Result<(), Box<dyn std::error::Error>>
{
    let temp = tempdir()?;
    let project = temp.path().join("project");
    fs::create_dir(&project)?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;

    store.save_registry(&Registry {
        projects: vec![project.clone()],
        excluded_projects: Vec::new(),
        drafts: vec![DraftSession {
            id: "pending".into(),
            app_session_id: 1,
            harness: Some(Backend::Pi),
            profile_id: None,
            project,
            created_ms: 1,
            submitted: true,
            session_path: None,
            title: Some("Pending session".into()),
            archived: false,
        }],
    })?;
    drop(store);

    let store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    let registry = store.load_registry()?;
    assert_eq!(registry.drafts.len(), 1);
    assert!(registry.drafts[0].submitted);
    assert_eq!(registry.drafts[0].session_path, None);
    assert_eq!(registry.drafts[0].title.as_deref(), Some("Pending session"));
    Ok(())
}

#[test]
fn parent_identity_survives_child_first_and_partial_indexing()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut child = persistence_summary(temp.path(), "child");
    child.parent_session = Some("root".into());
    let root = persistence_summary(temp.path(), "root");
    let mut unrelated = persistence_summary(temp.path(), "other");
    unrelated.id = root.id.clone();
    unrelated.harness = Backend::Codex;
    store.index_sessions(&[child.clone(), unrelated], false)?;
    store.index_sessions(std::slice::from_ref(&root), false)?;
    drop(store);

    let store = StateStore::open_at(&database)?;
    let cached = store.cached_sessions("")?;
    let cached_child = cached
        .iter()
        .find(|s| s.path == crate::sessions::normalize_session_path(&child.path))
        .expect("test operation should succeed");
    assert_eq!(cached_child.id, "child");
    assert_eq!(cached_child.parent_session.as_deref(), Some("root"));
    let connection = Connection::open(&database)?;
    let parent: (String, String) = connection.query_row(
        "SELECT p.backend_id, p.harness FROM sessions c JOIN sessions p ON p.id=c.parent_id
          WHERE c.backend_id='child'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    assert_eq!(parent, ("root".into(), "pi".into()));
    Ok(())
}

#[test]
fn discovery_keeps_project_excluded_until_explicitly_restored()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let project = temp.path().canonicalize()?;
    let database = temp.path().join("gui.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    store.save_registry(&Registry {
        projects: vec![],
        excluded_projects: vec![project.clone()],
        drafts: vec![],
    })?;
    store.index_sessions(&[persistence_summary(&project, "session")], false)?;
    drop(store);
    let mut store = StateStore::open_at(&database)?;
    let registry = store.load_registry()?;
    assert!(registry.projects.is_empty());
    assert_eq!(registry.excluded_projects, vec![project.clone()]);
    store.save_registry(&Registry {
        projects: vec![project.clone()],
        excluded_projects: vec![],
        drafts: vec![],
    })?;
    assert_eq!(store.load_registry()?.projects, vec![project]);
    assert!(store.load_registry()?.excluded_projects.is_empty());
    Ok(())
}

#[test]
fn discovery_prunes_only_disposable_catalog_rows() -> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    let sessions = ["disposable", "composer", "queued", "archive", "event"]
        .map(|id| persistence_summary(temp.path(), id));
    store.index_sessions(&sessions, false)?;
    store.save_composer_session(&ComposerRecord {
        target: format!("session:{}", sessions[1].path.display()),
        text: "unsent".into(),
        ..ComposerRecord::default()
    })?;
    store.enqueue_prompt(
        &format!("session:{}", sessions[2].path.display()),
        Backend::Pi,
        temp.path(),
        Some(&sessions[2].path),
        PromptMode::Normal,
        "queued",
        &[],
    )?;
    store.set_session_archived(&sessions[3].path, true)?;
    let mut foreign = sessions[3].clone();
    foreign.harness = Backend::Codex;
    foreign.id = "foreign-archive".into();
    store.index_sessions(&[foreign], false)?;
    let presentation = store.enqueue_prompt_with_presentation(
        &format!("session:{}", sessions[4].path.display()),
        Backend::Pi,
        temp.path(),
        Some(&sessions[4].path),
        PromptMode::Normal,
        "expanded",
        Some("display"),
        Some("invocation"),
        &[],
    )?;
    store.complete_delivered_prompt(
        presentation,
        &format!("session:{}", sessions[4].path.display()),
        Some(&sessions[4].path),
        "prune-presentation-delivered",
        false,
    )?;
    store.index_sessions(&[], true)?;
    let retained = store
        .cached_sessions("")?
        .into_iter()
        .map(|s| s.id)
        .collect::<std::collections::HashSet<_>>();
    assert_eq!(
        retained,
        ["composer", "queued", "archive", "event"]
            .map(String::from)
            .into()
    );
    assert_eq!(store.queued_prompts()?.len(), 1);
    assert_eq!(store.load_composer_sessions()?[0].text, "unsent");
    Ok(())
}

#[test]
fn accepted_pathless_draft_retains_presentation_and_outbox_ids_do_not_repeat()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let mut store = StateStore::open_at(&temp.path().join("gui.sqlite3"))?;
    let draft = DraftSession::new(
        Some(Backend::Pi),
        "pending".into(),
        0,
        temp.path().to_path_buf(),
        1,
    );
    store.allocate_app_session_id(&draft)?;
    let first = store.enqueue_prompt_with_presentation(
        "draft:pending",
        Backend::Pi,
        temp.path(),
        None,
        PromptMode::Normal,
        "expanded",
        Some("display"),
        Some("invocation"),
        &[],
    )?;
    store.complete_delivered_prompt(first, "draft:pending", None, "first-delivered", false)?;
    let mut registry = store.load_registry()?;
    assert!(registry.drafts[0].submitted);
    registry.drafts[0].session_path = Some(temp.path().join("bound.jsonl"));
    store.save_registry(&registry)?;
    assert_eq!(
        store.prompt_presentations(
            registry.drafts[0]
                .session_path
                .as_ref()
                .expect("test operation should succeed")
        )?[0]
            .display_message,
        "display"
    );
    let second = store.enqueue_prompt(
        "draft:pending",
        Backend::Pi,
        temp.path(),
        None,
        PromptMode::Normal,
        "next",
        &[],
    )?;
    assert!(second > first);
    store.complete_delivered_prompt(first, "draft:pending", None, "first-delivered", false)?;
    assert_eq!(store.queued_prompts()?[0].id, second);
    Ok(())
}

#[test]
fn worker_identity_binds_a_discovered_locator_without_creating_a_second_session()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("gui.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    store.save_worker_family(&crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: temp.path().to_path_buf(),
        parent_backend: Backend::Pi,
        parent_session: "parent".into(),
        child_backend: Backend::Codex,
        child_session: "child".into(),
        execution: None,
        routing: None,
    })?;
    let mut child = persistence_summary(temp.path(), "child");
    child.harness = Backend::Codex;
    store.index_sessions(
        &[persistence_summary(temp.path(), "parent"), child.clone()],
        false,
    )?;
    assert_eq!(store.cached_sessions("")?.len(), 2);
    let links = store.load_worker_families()?;
    assert_eq!(
        links[0].child_session,
        crate::sessions::normalize_session_path(&child.path).to_string_lossy()
    );
    let connection = Connection::open(&database)?;
    assert_eq!(
        connection.query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get::<_, i64>(0)
        })?,
        0
    );
    Ok(())
}

fn persistence_summary(project: &std::path::Path, id: &str) -> SessionSummary {
    session_from_cached(
        id.into(),
        project.join(format!("{id}.jsonl")),
        project.to_path_buf(),
        id.into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        id.into(),
    )
}

fn seed_legacy_database(
    database: &std::path::Path,
    version: i64,
    project: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    let connection = Connection::open(database)?;
    connection.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
         CREATE TABLE drafts (
           id TEXT PRIMARY KEY,
           project TEXT NOT NULL,
           created_ms INTEGER NOT NULL
         );
         CREATE TABLE sessions (
           path TEXT PRIMARY KEY,
           id TEXT NOT NULL,
           project TEXT NOT NULL,
           title TEXT NOT NULL,
           first_user_message TEXT NOT NULL,
           timestamp TEXT NOT NULL,
           parent_session TEXT,
           modified_ms INTEGER NOT NULL,
           file_size INTEGER NOT NULL,
           message_count INTEGER NOT NULL,
           input_tokens INTEGER NOT NULL,
           output_tokens INTEGER NOT NULL,
           cache_read_tokens INTEGER NOT NULL,
           cache_write_tokens INTEGER NOT NULL,
           total_tokens INTEGER NOT NULL,
           cost_micros INTEGER NOT NULL,
           search_text TEXT NOT NULL,
           settled_ms INTEGER
         );",
    )?;
    connection.execute(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?1)",
        [version],
    )?;
    connection.execute(
        "INSERT INTO drafts(id, project, created_ms) VALUES('legacy-draft', ?1, 7)",
        [project.to_string_lossy()],
    )?;
    if version == 1 {
        connection.execute_batch(
            "CREATE TABLE outbox (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               target TEXT NOT NULL,
               project TEXT NOT NULL,
               session_path TEXT,
               mode TEXT NOT NULL,
               message TEXT NOT NULL,
               state TEXT NOT NULL DEFAULT 'queued',
               created_ms INTEGER NOT NULL,
               error TEXT
             );",
        )?;
        connection.execute(
            "INSERT INTO outbox(target, project, mode, message, created_ms)
             VALUES('draft:legacy-draft', ?1, 'normal', 'legacy prompt', 8)",
            [project.to_string_lossy()],
        )?;
    } else {
        connection.execute_batch(
            "CREATE TABLE outbox (
               id INTEGER PRIMARY KEY AUTOINCREMENT,
               target TEXT NOT NULL,
               project TEXT NOT NULL,
               session_path TEXT,
               mode TEXT NOT NULL,
               message TEXT NOT NULL,
               state TEXT NOT NULL DEFAULT 'queued',
               created_ms INTEGER NOT NULL,
               error TEXT,
               images_json TEXT NOT NULL DEFAULT '[]'
             );",
        )?;
        let images =
            serde_json::to_string(&[PromptImage::new("aGVsbG8=".into(), "image/png".into())])?;
        connection.execute(
            "INSERT INTO outbox(
               target, project, mode, message, created_ms, images_json
             ) VALUES('draft:legacy-draft', ?1, 'normal', 'legacy prompt', 8, ?2)",
            params![project.to_string_lossy(), images],
        )?;
    }
    Ok(())
}

fn database_schema_version(database: &std::path::Path) -> rusqlite::Result<i64> {
    Connection::open(database)?.query_row(
        "SELECT CAST(value AS INTEGER) FROM meta WHERE key='schema_version'",
        [],
        |row| row.get(0),
    )
}

#[test]
fn concurrent_state_store_open_waits_for_schema_writers() -> Result<(), Box<dyn std::error::Error>>
{
    const OPENERS: usize = 8;

    let temp = tempdir()?;
    let database = Arc::new(temp.path().join("state/gui.sqlite3"));
    let barrier = Arc::new(Barrier::new(OPENERS));
    let handles = (0..OPENERS)
        .map(|_| {
            let database = database.clone();
            let barrier = barrier.clone();
            thread::spawn(move || {
                barrier.wait();
                StateStore::open_at(&database).map(drop)
            })
        })
        .collect::<Vec<_>>();

    for handle in handles {
        handle
            .join()
            .map_err(|_| std::io::Error::other("state opener panicked"))?
            .map_err(std::io::Error::other)?;
    }
    Ok(())
}

#[test]
fn fresh_state_store_has_no_custom_worker_profiles() -> Result<(), String> {
    let temp = tempdir().map_err(|error| error.to_string())?;
    let store = StateStore::open_at(&temp.path().join("settings.sqlite3"))?;
    let profiles = store.load_worker_profiles()?;
    assert_eq!(profiles.profiles.len(), 4);
    assert!(
        profiles
            .profiles
            .iter()
            .all(|profile| profile.models.is_empty())
    );
    Ok(())
}

#[test]
fn worker_tasks_customization_and_deletion_survive_reopen() -> Result<(), String> {
    let temp = tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("settings.sqlite3");
    let store = StateStore::open_at(&database)?;
    let mut tasks = test_worker_profiles();
    store.save_worker_profiles(&tasks)?;
    assert!(tasks.profiles.len() > 4);
    tasks.profiles[0].description = "Review security-sensitive changes.".into();
    tasks.profiles.retain(|profile| profile.name != "fast");
    store.save_worker_profiles(&tasks)?;
    assert_eq!(
        StateStore::open_at(&database)?.load_worker_profiles()?,
        tasks
    );
    tasks.profiles.retain(|profile| {
        matches!(
            profile.name.as_str(),
            "smartest" | "smart" | "standard" | "light"
        )
    });
    store.save_worker_profiles(&tasks)?;
    assert_eq!(
        StateStore::open_at(&database)?.load_worker_profiles()?,
        tasks
    );
    Ok(())
}

#[test]
fn settings_save_independently_and_reject_invalid_values() -> Result<(), String> {
    let temp = tempdir().map_err(|error| error.to_string())?;
    let store = StateStore::open_at(&temp.path().join("settings.sqlite3"))?;
    store.save_network_proxy(Some("http://proxy.example:8080"))?;
    let original = test_worker_profiles();
    store.save_worker_profiles(&original)?;
    let mut invalid = original.clone();
    invalid.profiles[0].models[0].provider.clear();
    assert!(store.save_worker_profiles(&invalid).is_err());
    assert_eq!(
        store.load_network_proxy()?.as_deref(),
        Some("http://proxy.example:8080")
    );
    assert_eq!(store.load_worker_profiles()?, original);
    let mut valid = original;
    valid.profiles[0].name = "audit".into();
    store.save_worker_profiles(&valid)?;
    assert_eq!(
        store.load_network_proxy()?.as_deref(),
        Some("http://proxy.example:8080")
    );
    assert!(store.save_network_proxy(Some("not a proxy")).is_err());
    assert_eq!(
        store.load_network_proxy()?.as_deref(),
        Some("http://proxy.example:8080")
    );
    store.save_network_proxy(None)?;
    assert_eq!(store.load_network_proxy()?, None);
    assert_eq!(store.load_worker_profiles()?, valid);
    Ok(())
}

fn test_worker_profiles() -> crate::agents::WorkerProfiles {
    crate::agents::WorkerProfiles::from_saved(
        serde_json::from_str(include_str!("../../../tests/fixtures/worker_profiles.json"))
            .expect("historical worker profiles"),
    )
    .expect("migrated worker profiles")
}

#[test]
fn cross_harness_worker_families_survive_reopen() -> Result<(), String> {
    let temp = tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("settings.sqlite3");
    let execution = crate::agents::WorkerExecution {
        harness: Backend::OpenCode,
        provider: "opencode-go".into(),
        model: "glm-5.3-flash".into(),
        effort: None,
        service_tier: None,
    };
    let link = crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: temp.path().to_owned(),
        child_backend: Backend::OpenCode,
        child_session: "child-session".into(),
        parent_backend: Backend::Pi,
        parent_session: "/sessions/parent.jsonl".into(),
        execution: Some(execution.clone()),
        routing: Some(crate::agents::WorkerRouting {
            name: "research".into(),
            assignment: crate::agents::WorkerAssignment {
                harness_profile_id: None,
                profile: "fast".into(),
                execution,
            },
            access_mode: crate::agents::HarnessAccessMode::Sandboxed,
        }),
    };
    let mut store = StateStore::open_at(&database)?;
    store.save_worker_family(&link)?;
    store.save_worker_family(&link)?;
    let mut persisted_link = link.clone();
    persisted_link.project = link
        .project
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let restored = StateStore::open_at(&database)?.load_worker_families()?;
    assert!(matches!(
        restored[0].parent_key,
        Some(crate::sessions::SessionKey::App(_))
    ));
    assert!(matches!(
        restored[0].child_key,
        Some(crate::sessions::SessionKey::App(_))
    ));
    persisted_link.parent_key = restored[0].parent_key.clone();
    persisted_link.child_key = restored[0].child_key.clone();
    assert_eq!(restored, vec![persisted_link]);
    let mut session = session_from_cached(
        link.child_session.clone(),
        PathBuf::from(&link.child_session),
        link.project.clone(),
        "Worker".into(),
        String::new(),
        String::new(),
        None,
        SystemTime::now(),
        0,
        UsageSummary::default(),
        false,
        false,
        String::new(),
    );
    session.harness = link.child_backend;
    store.replace_sessions(&[session])?;
    drop(store);
    let store = StateStore::open_at(&database)?;
    let cached = store.cached_sessions("")?;
    assert_eq!(
        cached[0].model,
        Some(("opencode-go".into(), "glm-5.3-flash".into()))
    );
    assert_eq!(cached[0].worker_profile.as_deref(), Some("fast"));
    assert_eq!(cached[0].thinking_level, None);

    let mut legacy = serde_json::to_value(&link).map_err(|error| error.to_string())?;
    legacy
        .as_object_mut()
        .expect("test operation should succeed")
        .remove("execution");
    legacy
        .as_object_mut()
        .expect("test operation should succeed")
        .remove("routing");
    let legacy: crate::agents::WorkerFamilyLink =
        serde_json::from_value(legacy).map_err(|error| error.to_string())?;
    assert!(legacy.execution.is_none());
    assert!(legacy.routing.is_none());
    drop(store);
    let connection = Connection::open(&database).map_err(|error| error.to_string())?;
    connection
        .execute("UPDATE worker_families SET execution_json='{'", [])
        .map_err(|error| error.to_string())?;
    drop(connection);
    let restored = StateStore::open_at(&database)?.load_worker_routes()?;
    assert_eq!(restored.len(), 1);
    assert!(restored[0].execution.is_none());
    assert_eq!(
        restored[0]
            .routing
            .as_ref()
            .map(|routing| routing.name.as_str()),
        Some("research")
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn legacy_worker_family_project_alias_is_normalized_on_read() -> Result<(), String> {
    let temp = tempdir().map_err(|error| error.to_string())?;
    let database = temp.path().join("settings.sqlite3");
    let project = temp.path().join("project");
    let alias = temp.path().join("project-alias");
    fs::create_dir(&project).map_err(|error| error.to_string())?;
    symlink(&project, &alias).map_err(|error| error.to_string())?;
    let project = project.canonicalize().map_err(|error| error.to_string())?;
    let link = crate::agents::WorkerFamilyLink {
        child_key: None,
        parent_key: None,
        project: project.clone(),
        child_backend: Backend::Codex,
        child_session: "child".into(),
        parent_backend: Backend::Pi,
        parent_session: "parent".into(),
        execution: None,
        routing: None,
    };
    let store = StateStore::open_at(&database)?;
    store.save_worker_family(&link)?;
    drop(store);
    let connection = Connection::open(&database).map_err(|error| error.to_string())?;
    connection
        .execute(
            "UPDATE projects SET path=?1 WHERE path=?2",
            params![alias.to_string_lossy(), project.to_string_lossy()],
        )
        .map_err(|error| error.to_string())?;
    drop(connection);

    let restored = StateStore::open_at(&database)?.load_worker_families()?;
    let mut expected = link;
    expected.parent_key = restored[0].parent_key.clone();
    expected.child_key = restored[0].child_key.clone();
    assert_eq!(restored, vec![expected]);
    Ok(())
}

#[test]
fn typed_backend_persistence_preserves_unselected_drafts_and_rejects_unknown_names()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("state.sqlite3");
    let mut store = StateStore::open_at(&database)?;
    let mut drafts = vec![DraftSession::new(
        None,
        "unselected".into(),
        0,
        temp.path().into(),
        1,
    )];
    drafts.extend(Backend::ALL.into_iter().map(|backend| {
        DraftSession::new(Some(backend), backend.to_string(), 0, temp.path().into(), 2)
    }));
    store.save_registry(&Registry {
        projects: vec![temp.path().into()],
        excluded_projects: vec![],
        drafts,
    })?;
    let saved = store.load_registry()?;
    assert_eq!(
        saved
            .drafts
            .iter()
            .find(|d| d.id == "unselected")
            .expect("unselected draft")
            .harness,
        None
    );
    for backend in Backend::ALL {
        assert_eq!(
            saved
                .drafts
                .iter()
                .find(|d| d.id == backend.as_str())
                .expect("backend draft")
                .harness,
            Some(backend)
        );
    }
    let connection = Connection::open(&database)?;
    let stored: String = connection.query_row(
        "SELECT harness FROM sessions WHERE client_key='unselected'",
        [],
        |row| row.get(0),
    )?;
    assert_eq!(stored, "");
    connection.execute(
        "UPDATE sessions SET harness='unknown' WHERE client_key='unselected'",
        [],
    )?;
    assert!(store.load_registry().is_err());
    Ok(())
}

#[test]
fn theme_save_rolls_back_library_when_selection_write_fails()
-> Result<(), Box<dyn std::error::Error>> {
    let temp = tempdir()?;
    let database = temp.path().join("themes.sqlite3");
    let store = StateStore::open_at(&database)?;
    store.save_theme_settings("original", "Original")?;
    Connection::open(&database)?.execute_batch(
        "CREATE TRIGGER reject_theme_selection BEFORE UPDATE ON meta
         WHEN NEW.key='theme_selected' BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
    )?;
    assert!(
        store
            .save_theme_settings("replacement", "Replacement")
            .is_err()
    );
    let reopened = StateStore::open_at(&database)?;
    assert_eq!(reopened.load_theme_css()?.as_deref(), Some("original"));
    assert_eq!(reopened.load_active_theme()?.as_deref(), Some("Original"));
    Ok(())
}

#[test]
fn panel_layout_ignores_retired_notifications_fields() {
    let layout: PanelLayout = serde_json::from_value(serde_json::json!({
        "session_rail_hidden": true,
        "run_panel_hidden": false,
        "notifications_collapsed": false,
        "notifications_height": 240.0,
        "archived_expanded": true,
        "archived_height": 160.0
    }))
    .expect("existing saved panel layout");
    assert!(layout.session_rail_hidden);
    assert!(layout.archived_expanded);
    assert_eq!(layout.archived_height, Some(160.0));
    assert_eq!(layout.working_height, None);
}
