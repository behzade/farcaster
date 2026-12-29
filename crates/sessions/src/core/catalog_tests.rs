use super::*;
use crate::{SessionImport, UsageSummary};
use farcaster_contracts::Backend;
use std::{path::PathBuf, time::SystemTime};

fn session(id: &str, path: &str, parent: Option<&str>) -> SessionSummary {
    SessionSummary::import(SessionImport {
        id: id.into(),
        harness: Backend::Codex,
        path: PathBuf::from(path),
        project: "/project".into(),
        title: id.into(),
        first_user_message: String::new(),
        timestamp: String::new(),
        parent_session: parent.map(str::to_owned),
        forked_from: None,
        modified: SystemTime::now(),
        message_count: 0,
        usage: UsageSummary::default(),
        archived: false,
        is_running: false,
        search: String::new(),
    })
}

#[test]
fn same_native_id_in_two_profiles_has_separate_families() {
    let sessions = vec![
        session("root", "/locators/codex-cli/root", None),
        session(
            "root",
            "/locators/profiles/11111111-1111-4111-8111-111111111111/codex-cli/root",
            None,
        ),
        session(
            "child",
            "/locators/profiles/11111111-1111-4111-8111-111111111111/codex-cli/child",
            Some("root"),
        ),
    ];
    let built_in =
        session_family_for_path(&sessions, Path::new("/locators/codex-cli/root")).unwrap();
    assert_eq!(built_in.len(), 1);
    let custom = session_family_for_path(
        &sessions,
        Path::new("/locators/profiles/11111111-1111-4111-8111-111111111111/codex-cli/root"),
    )
    .unwrap();
    assert_eq!(custom.len(), 2);
    assert_eq!(custom[1].id, "child");
}

#[test]
fn archived_family_guard_treats_unresolved_parents_as_roots() {
    let mut native_orphan = session("native-orphan", "/native-orphan", Some("missing"));
    native_orphan.archived = true;
    let mut app_orphan = session("app-orphan", "/app-orphan", Some("homonym"));
    app_orphan.archived = true;
    app_orphan.parent_app_session_id = Some(999);
    let mut homonym = session("homonym", "/homonym", None);
    homonym.app_session_id = 1;
    let rows = vec![native_orphan, app_orphan, homonym];
    for orphan in &rows[..2] {
        assert_eq!(
            archived_root_family_for_path(&rows, &orphan.path),
            Some(vec![orphan])
        );
    }
}

#[test]
fn archived_family_guard_rejects_a_resolved_application_parent_without_native_parent() {
    let mut root = session("root", "/root", None);
    root.app_session_id = 1;
    root.archived = true;
    let mut child = session("child", "/child", None);
    child.parent_app_session_id = Some(1);
    child.archived = true;
    let rows = vec![root, child];
    assert!(archived_root_family_for_path(&rows, &rows[1].path).is_none());
    assert_eq!(
        archived_root_family_for_path(&rows, &rows[0].path),
        Some(vec![&rows[0], &rows[1]])
    );
}

#[test]
fn checked_family_keeps_shared_paths_separate_and_rejects_changed_membership() {
    let a = session("a", "/shared", None).with_app_session_id(1);
    let mut b = session("b", "/shared", None).with_app_session_id(2);
    b.harness = Backend::Pi;
    let child = session("child", "/child", Some("a")).with_app_session_id(3);
    let mut catalog = crate::SessionCatalog::from(vec![a.clone(), b.clone(), child.clone()]);
    assert!(session_family_for_path(&catalog, &a.path).is_none());
    assert_eq!(descendant_sessions_for_root(&catalog, &b), Vec::new());
    let family = catalog.checked_family(&a.catalog_key()).unwrap();
    assert_eq!(&*family, &[a.clone(), child]);
    assert_eq!(&*catalog.checked_family(&b.catalog_key()).unwrap(), &[b]);
    catalog[0].is_running = true;
    assert!(catalog.recheck_family(&family).is_some());
    catalog[2].id = "replacement".into();
    assert!(catalog.recheck_family(&family).is_none());
    catalog.pop();
    assert!(catalog.recheck_family(&family).is_none());
    catalog.push(session("a", "/another", None).with_app_session_id(4));
    assert!(catalog.checked_family(&a.catalog_key()).is_none());
    catalog.pop();
    catalog.push(a.clone());
    assert!(catalog.checked_family(&a.catalog_key()).is_none());
    let legacy = session("legacy", "/legacy", None);
    let catalog = crate::SessionCatalog::from(vec![legacy.clone(), legacy.clone()]);
    assert!(catalog.checked_family(&legacy.catalog_key()).is_none());
}
