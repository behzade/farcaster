use super::*;

#[test]
fn voice_defaults_on_and_preserves_an_explicit_choice() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("state.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert!(store.load_voice_enabled()?);
    store.save_voice_enabled(false)?;
    drop(store);
    let store = StateStore::open_at(&database)?;
    assert!(!store.load_voice_enabled()?);
    store.save_voice_enabled(true)?;
    drop(store);
    assert!(StateStore::open_at(&database)?.load_voice_enabled()?);
    Ok(())
}

#[test]
fn voice_shortcut_persists_and_reset_restores_defaults() -> Result<(), Box<dyn std::error::Error>> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("state.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_voice_shortcut()?, None);
    store.save_voice_shortcut(Some("ctrl-alt-v"))?;
    drop(store);
    let store = StateStore::open_at(&database)?;
    assert_eq!(store.load_voice_shortcut()?.as_deref(), Some("ctrl-alt-v"));
    store.save_voice_shortcut(None)?;
    drop(store);
    assert_eq!(StateStore::open_at(&database)?.load_voice_shortcut()?, None);
    Ok(())
}

#[test]
fn dismissed_session_store_migrations_persist_across_reopens() -> Result<(), Box<dyn std::error::Error>>
{
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("state.sqlite3");
    let store = StateStore::open_at(&database)?;
    assert!(store.load_dismissed_session_store_migrations()?.is_empty());
    store.dismiss_session_store_migration("antigravity-app-data-dir-v1")?;
    store.dismiss_session_store_migration("antigravity-app-data-dir-v1")?;
    drop(store);
    let reopened = StateStore::open_at(&database)?;
    let dismissed = reopened.load_dismissed_session_store_migrations()?;
    assert_eq!(dismissed.len(), 1);
    assert!(dismissed.contains("antigravity-app-data-dir-v1"));
    Ok(())
}
