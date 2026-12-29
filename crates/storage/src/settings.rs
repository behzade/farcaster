use super::*;
use crate::agents::Backend;

#[cfg(test)]
#[path = "settings_tests.rs"]
mod tests;

pub(super) fn write_meta(db: &Connection, key: &str, value: Option<&str>) -> rusqlite::Result<()> {
    match value {
        Some(value) => db.execute(
            "INSERT INTO meta(key,value) VALUES(?1,?2)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [key, value],
        ),
        None => db.execute("DELETE FROM meta WHERE key=?1", [key]),
    }
    .map(|_| ())
}

pub(super) fn save_preferred_harness(db: &Connection, harness: Backend) -> Result<(), String> {
    write_meta(db, "preferred_harness", Some(harness.as_str()))
        .map_err(|error| format!("save preferred harness: {error}"))
}

pub(super) fn save_preferred_profile_id(db: &Connection, id: Option<&str>) -> Result<(), String> {
    write_meta(db, "preferred_harness_profile", id)
        .map_err(|error| format!("save preferred harness profile: {error}"))
}

pub(super) fn read_harness_profiles(
    connection: &Connection,
) -> Result<Vec<agents::HarnessProfile>, String> {
    let saved: Option<String> = connection
        .query_row(
            "SELECT value FROM meta WHERE key='harness_profiles'",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(|error| format!("load harness profiles: {error}"))?;
    Ok(saved
        .map(|saved| serde_json::from_str(&saved))
        .transpose()
        .map_err(|error| format!("decode harness profiles: {error}"))?
        .unwrap_or_default())
}

pub(super) fn read_profile_history<T>(
    profiles: &[agents::HarnessProfile],
    backend: Backend,
    path: &Path,
    stored_profile: Option<String>,
    read: impl FnOnce(Backend, &Path, Option<&agents::HarnessProfile>) -> Option<T>,
) -> Option<T> {
    let locator_profile = agents::profile_id_from_locator(path);
    if matches!((&stored_profile, &locator_profile), (Some(a), Some(b)) if a != b) {
        return None;
    }
    let profile = match stored_profile.or(locator_profile) {
        Some(id) => Some(
            profiles
                .iter()
                .find(|p| p.id == id && p.backend == backend)?,
        ),
        None => None,
    };
    read(backend, path, profile)
}

fn family_session_id(
    transaction: &rusqlite::Transaction<'_>,
    key: Option<&crate::sessions::SessionKey>,
    harness: Backend,
    legacy: &str,
    project_id: i64,
    locator_root: &Path,
) -> Result<i64, String> {
    use crate::sessions::SessionKey;
    let resolved: Option<i64> = match key {
        Some(SessionKey::App(id)) => transaction
            .query_row(
                "SELECT id FROM sessions WHERE id=?1 AND harness=?2 AND project_id=?3",
                params![id.get(), harness.as_str(), project_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())?,
        Some(SessionKey::Locator {
            harness: keyed_harness,
            profile_id,
            path,
        }) => {
            if *keyed_harness != harness {
                return Err("worker family backend does not match its session key".into());
            }
            transaction.query_row(
                "SELECT id FROM sessions WHERE locator=?1 AND harness=?2 AND project_id=?3 AND profile_id IS ?4",
                params![path.to_string_lossy().as_ref(), harness.as_str(), project_id, profile_id], |row| row.get(0),
            ).optional().map_err(|error| error.to_string())?
        }
        None => {
            return ensure_locator_session(transaction, harness, legacy, project_id, locator_root);
        }
    };
    resolved.ok_or_else(|| {
        "worker family session key is no longer indexed; rebind before saving".into()
    })
}

pub(super) fn save_worker_family_in(
    transaction: &Transaction<'_>,
    image_directory: &Path,
    link: &crate::agents::WorkerFamilyLink,
) -> Result<(), String> {
    let project_id = ensure_project(transaction, &link.project, u64_to_i64(now_ms()))?;
    let locator_root = image_directory
        .parent()
        .ok_or("state image directory has no parent")?
        .join("session-locators");
    let locator_root = super::identity::family_locator_root(&locator_root, &link.project);
    let parent_id = family_session_id(
        transaction,
        link.parent_key.as_ref(),
        link.parent_backend,
        &link.parent_session,
        project_id,
        &locator_root,
    )?;
    let child_id = family_session_id(
        transaction,
        link.child_key.as_ref(),
        link.child_backend,
        &link.child_session,
        project_id,
        &locator_root,
    )?;
    transaction
        .execute(
            "UPDATE sessions SET parent_id=?2 WHERE id=?1",
            params![child_id, parent_id],
        )
        .map_err(|error| error.to_string())?;
    let execution = serde_json::to_string(&link.execution).map_err(|error| error.to_string())?;
    let routing = link
        .routing
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| error.to_string())?;
    if let Some(routing) = &link.routing {
        transaction
            .execute(
                "UPDATE worker_families SET routing_json=NULL
                   WHERE child_id != ?1
                     AND child_id IN (SELECT id FROM sessions WHERE parent_id=?2)
                     AND json_valid(routing_json)
                     AND lower(json_extract(routing_json, '$.name'))=lower(?3)",
                params![child_id, parent_id, routing.name],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction
        .execute(
            "INSERT INTO worker_families(child_id, execution_json, routing_json)
             VALUES(?1, ?2, ?3)
             ON CONFLICT(child_id) DO UPDATE SET
               execution_json=excluded.execution_json,
               routing_json=excluded.routing_json",
            params![child_id, execution, routing],
        )
        .map_err(|error| error.to_string())?;
    if let Some(execution) = &link.execution {
        transaction
            .execute(
                "INSERT INTO session_models(session_id, provider, model, effort)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(session_id) DO UPDATE SET
                   provider=excluded.provider, model=excluded.model, effort=excluded.effort",
                params![
                    child_id,
                    execution.provider,
                    execution.model,
                    execution.effort
                ],
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn stored_family_identity(
    locator_root: &Path,
    project: &Path,
    harness: Backend,
    locator: Option<String>,
    backend_id: Option<String>,
) -> String {
    let Some(locator) = locator else {
        return backend_id.unwrap_or_default();
    };
    let Some(backend_id) = backend_id else {
        return locator;
    };
    let encoded = url::form_urlencoded::byte_serialize(backend_id.as_bytes()).collect::<String>();
    let legacy_synthetic = locator_root.join(harness.as_str()).join(&encoded);
    let scoped_synthetic = super::identity::family_locator_root(locator_root, project)
        .join(harness.as_str())
        .join(encoded);
    let locator = crate::sessions::normalize_session_path(Path::new(&locator));
    if locator == crate::sessions::normalize_session_path(&legacy_synthetic)
        || locator == crate::sessions::normalize_session_path(&scoped_synthetic)
    {
        backend_id
    } else {
        locator.to_string_lossy().into_owned()
    }
}

impl StateStore {
    pub fn load_voice_shortcut(&self) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key='voice_shortcut'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("load voice shortcut: {error}"))
    }

    pub fn save_voice_shortcut(&self, shortcut: Option<&str>) -> Result<(), String> {
        let result = match shortcut {
            Some(shortcut) => self.connection.execute(
                "INSERT INTO meta(key, value) VALUES('voice_shortcut', ?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [shortcut],
            ),
            None => self
                .connection
                .execute("DELETE FROM meta WHERE key='voice_shortcut'", []),
        };
        result
            .map(|_| ())
            .map_err(|error| format!("save voice shortcut: {error}"))
    }

    pub fn load_voice_enabled(&self) -> Result<bool, String> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key='voice_enabled'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map(|value| value.as_deref() != Some("false"))
            .map_err(|error| format!("load voice setting: {error}"))
    }

    pub fn save_voice_enabled(&self, enabled: bool) -> Result<(), String> {
        self.connection
            .execute(
                "INSERT INTO meta(key, value) VALUES('voice_enabled', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [if enabled { "true" } else { "false" }],
            )
            .map(|_| ())
            .map_err(|error| format!("save voice setting: {error}"))
    }

    pub fn harness_profile_in_use(&self, id: &str) -> Result<bool, String> {
        self.connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE profile_id=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(|error| error.to_string())
    }

    pub fn load_harness_profiles(&self) -> Result<Vec<crate::agents::HarnessProfile>, String> {
        let profiles = read_harness_profiles(&self.connection)?;
        validate_harness_profiles(&profiles)?;
        Ok(profiles)
    }

    pub fn save_harness_profiles(
        &self,
        profiles: &[crate::agents::HarnessProfile],
    ) -> Result<(), String> {
        validate_harness_profiles(profiles)?;
        let saved = serde_json::to_string(profiles)
            .map_err(|error| format!("encode harness profiles: {error}"))?;
        self.connection
            .execute(
                "INSERT INTO meta(key, value) VALUES('harness_profiles', ?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [saved],
            )
            .map(|_| ())
            .map_err(|error| format!("save harness profiles: {error}"))
    }

    pub fn load_preferred_profile_id(&self) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key='preferred_harness_profile'",
                [],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| format!("load preferred harness profile: {error}"))
    }

    pub fn save_preferred_profile_id(&self, id: Option<&str>) -> Result<(), String> {
        save_preferred_profile_id(&self.connection, id)
    }

    pub fn load_group_sessions_by_project(&self) -> Result<bool, String> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key='group_sessions_by_project'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map(|value| value.as_deref() == Some("true"))
            .map_err(|error| format!("load session grouping setting: {error}"))
    }

    pub fn save_group_sessions_by_project(&self, expanded: bool) -> Result<(), String> {
        self.connection
            .execute(
                "INSERT INTO meta(key, value) VALUES('group_sessions_by_project', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [if expanded { "true" } else { "false" }],
            )
            .map(|_| ())
            .map_err(|error| format!("save session grouping setting: {error}"))
    }

    pub fn load_expand_transcript_folders(&self) -> Result<bool, String> {
        self.connection
            .query_row(
                "SELECT value FROM meta WHERE key='expand_transcript_folders'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map(|value| value.as_deref() == Some("true"))
            .map_err(|error| format!("load transcript folder setting: {error}"))
    }

    pub fn save_expand_transcript_folders(&self, expanded: bool) -> Result<(), String> {
        self.connection
            .execute(
                "INSERT INTO meta(key, value) VALUES('expand_transcript_folders', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [if expanded { "true" } else { "false" }],
            )
            .map(|_| ())
            .map_err(|error| format!("save transcript folder setting: {error}"))
    }

    pub fn load_preferred_harness(&self, project: &Path) -> Result<Option<Backend>, String> {
        let normalized_project = crate::sessions::normalize_session_path(project);
        let legacy_project = project.to_string_lossy();
        self.connection
            .query_row(
                "SELECT COALESCE(
                    (SELECT value FROM meta WHERE key='preferred_harness'),
                    (SELECT harness FROM sessions
                     WHERE submitted=1 AND client_key IS NOT NULL
                       AND project_id IN (SELECT id FROM projects WHERE path IN (?1, ?2))
                       AND parent_id IS NULL AND parent_backend_id IS NULL
                     ORDER BY created_ms DESC, id DESC LIMIT 1))",
                [
                    normalized_project.to_string_lossy().as_ref(),
                    legacy_project.as_ref(),
                ],
                |row| row.get(0),
            )
            .map_err(|error| format!("load preferred harness: {error}"))
            .and_then(|harness: Option<String>| match harness {
                Some(harness) if harness.trim().is_empty() => {
                    Err("The saved backend is empty. Choose a backend.".into())
                }
                Some(harness) => harness.parse().map(Some),
                None => Ok(None),
            })
    }

    pub fn save_preferred_harness(&self, harness: Backend) -> Result<(), String> {
        save_preferred_harness(&self.connection, harness)
    }

    pub fn save_worker_family(&self, link: &crate::agents::WorkerFamilyLink) -> Result<(), String> {
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|error| error.to_string())?;
        save_worker_family_in(&transaction, &self.image_directory, link)?;
        transaction.commit().map_err(|error| error.to_string())
    }

    #[cfg(test)]
    pub fn load_worker_families(&self) -> Result<Vec<crate::agents::WorkerFamilyLink>, String> {
        self.load_worker_families_filtered(false)
    }

    pub fn load_worker_routes(&self) -> Result<Vec<crate::agents::WorkerFamilyLink>, String> {
        self.load_worker_families_filtered(true)
    }

    fn load_worker_families_filtered(
        &self,
        active_only: bool,
    ) -> Result<Vec<crate::agents::WorkerFamilyLink>, String> {
        let locator_root = self
            .image_directory
            .parent()
            .ok_or("state image directory has no parent")?
            .join("session-locators");
        let active_filter = if active_only {
            "WHERE p.deleted_at IS NULL
               AND child.archived_at IS NULL
               AND parent.archived_at IS NULL"
        } else {
            ""
        };
        let query = format!(
            "SELECT child.harness, child.locator, child.backend_id,
                        parent.harness, parent.locator, parent.backend_id,
                        p.path, f.execution_json, f.routing_json, child.id, parent.id
                   FROM worker_families f
                   JOIN sessions child ON child.id = f.child_id
                   JOIN sessions parent ON parent.id = child.parent_id
                   JOIN projects p ON p.id = child.project_id
                   {active_filter}"
        );
        let mut statement = self
            .connection
            .prepare(&query)
            .map_err(|error| error.to_string())?;
        statement
            .query_map([], |row| {
                Ok((
                    super::backend::get(row, 0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    super::backend::get(row, 3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, i64>(9)?,
                    row.get::<_, i64>(10)?,
                ))
            })
            .map_err(|error| error.to_string())?
            .map(|row| {
                let (
                    child_backend,
                    child_locator,
                    child_backend_id,
                    parent_backend,
                    parent_locator,
                    parent_backend_id,
                    project,
                    execution,
                    routing,
                    child_id,
                    parent_id,
                ) = row.map_err(|error| error.to_string())?;
                let execution = execution.and_then(|value| {
                    serde_json::from_str(&value)
                        .map_err(|error| {
                            log::warn!("Ignore malformed worker execution: {error}");
                        })
                        .ok()
                        .flatten()
                });
                let routing: Option<crate::agents::WorkerRouting> = routing.and_then(|value| {
                    serde_json::from_str(&value)
                        .map_err(|error| {
                            log::warn!("Ignore malformed worker routing: {error}");
                        })
                        .ok()
                });
                Ok(crate::agents::WorkerFamilyLink {
                    project: crate::sessions::normalize_session_path(Path::new(&project)),
                    child_session: stored_family_identity(
                        &locator_root,
                        Path::new(&project),
                        child_backend,
                        child_locator,
                        child_backend_id,
                    ),
                    child_backend,
                    parent_session: stored_family_identity(
                        &locator_root,
                        Path::new(&project),
                        parent_backend,
                        parent_locator,
                        parent_backend_id,
                    ),
                    parent_backend,
                    child_key: crate::sessions::AppSessionId::new(child_id)
                        .map(crate::sessions::SessionKey::App),
                    parent_key: crate::sessions::AppSessionId::new(parent_id)
                        .map(crate::sessions::SessionKey::App),
                    execution,
                    routing,
                })
            })
            .collect()
    }

    pub fn load_worker_profiles(&self) -> Result<crate::agents::WorkerProfiles, String> {
        let tasks = self
            .load_json_setting("worker_tasks_json", "worker profiles")?
            .map(crate::agents::WorkerProfiles::from_saved)
            .transpose()?
            .unwrap_or_default();
        tasks.validate()?;
        Ok(tasks)
    }

    pub fn save_worker_profiles(
        &self,
        tasks: &crate::agents::WorkerProfiles,
    ) -> Result<(), String> {
        tasks.validate()?;
        self.save_json_setting("worker_tasks_json", "worker profiles", tasks)
    }

    pub fn load_window_placement(&self) -> Result<Option<WindowPlacement>, String> {
        self.load_json_setting("window_placement_json", "window placement")
    }

    pub fn save_window_placement(&self, placement: &WindowPlacement) -> Result<(), String> {
        self.save_json_setting("window_placement_json", "window placement", placement)
    }

    pub fn load_session_order(&self) -> Result<sessions::SessionOrder, String> {
        match self.load_sidebar_setting("session_rail_order", "session order")? {
            Some(order) => Ok(order),
            None => Ok(sessions::SessionOrder::from_legacy(
                &self.load_app_session_order()?,
            )),
        }
    }

    pub fn load_app_session_order(&self) -> Result<Vec<i64>, String> {
        Ok(self
            .load_json_setting("app_session_order_json", "application session order")?
            .unwrap_or_default())
    }

    pub fn save_app_session_order(&self, order: &[i64]) -> Result<(), String> {
        self.save_json_setting("app_session_order_json", "application session order", order)
    }

    pub fn load_network_proxy(&self) -> Result<Option<String>, String> {
        self.load_text_setting("network_proxy", "network proxy")
    }

    pub fn save_network_proxy(&self, proxy: Option<&str>) -> Result<(), String> {
        if let Some(proxy) = proxy {
            crate::access::validate_app_proxy(proxy)?;
        }
        self.ensure_ui_state()?;
        self.connection
            .execute("UPDATE ui_state SET network_proxy=?1 WHERE id=1", [proxy])
            .map(|_| ())
            .map_err(|error| format!("save network proxy: {error}"))
    }

    pub fn load_builtin_mcp_enabled(&self) -> Result<bool, String> {
        let value = self
            .connection
            .query_row(
                "SELECT builtin_mcp_enabled FROM ui_state WHERE id=1",
                [],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| format!("load built-in MCP setting: {error}"))?;
        Ok(!matches!(value, Some(0)))
    }

    pub fn save_builtin_mcp_enabled(&self, enabled: bool) -> Result<(), String> {
        self.ensure_ui_state()?;
        self.connection
            .execute(
                "UPDATE ui_state SET builtin_mcp_enabled=?1 WHERE id=1",
                [i64::from(enabled)],
            )
            .map(|_| ())
            .map_err(|error| format!("save built-in MCP setting: {error}"))
    }

    pub fn load_configuration_catalogs(&self) -> Result<Vec<CachedConfigurationCatalog>, String> {
        self.load_json_setting("configuration_catalogs_json", "configuration catalogs")
            .map(Option::unwrap_or_default)
            .map(normalize_configuration_catalogs)
    }

    pub fn save_configuration_catalogs(
        &self,
        catalogs: &[CachedConfigurationCatalog],
    ) -> Result<(), String> {
        self.save_json_setting(
            "configuration_catalogs_json",
            "configuration catalogs",
            &normalize_configuration_catalogs(catalogs.to_vec()),
        )
    }

    pub fn load_session_control_defaults(
        &self,
    ) -> Result<Vec<CachedSessionControlDefaults>, String> {
        self.load_json_setting("session_control_defaults_json", "session control defaults")
            .map(Option::unwrap_or_default)
    }

    pub fn save_session_control_defaults(
        &self,
        defaults: &[CachedSessionControlDefaults],
    ) -> Result<(), String> {
        self.save_json_setting(
            "session_control_defaults_json",
            "session control defaults",
            defaults,
        )
    }

    fn load_json_setting<T: DeserializeOwned>(
        &self,
        column: &str,
        subject: &str,
    ) -> Result<Option<T>, String> {
        let stored = self.load_text_setting(column, subject)?;
        stored
            .map(|value| {
                serde_json::from_str(&value).map_err(|error| format!("decode {subject}: {error}"))
            })
            .transpose()
    }

    fn save_json_setting<T: Serialize + ?Sized>(
        &self,
        column: &str,
        subject: &str,
        value: &T,
    ) -> Result<(), String> {
        let value =
            serde_json::to_string(value).map_err(|error| format!("encode {subject}: {error}"))?;
        self.ensure_ui_state()?;
        self.connection
            .execute(
                &format!("UPDATE ui_state SET {column}=?1 WHERE id=1"),
                [value],
            )
            .map(|_| ())
            .map_err(|error| format!("save {subject}: {error}"))
    }

    fn load_text_setting(&self, column: &str, subject: &str) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                &format!("SELECT {column} FROM ui_state WHERE id=1"),
                [],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()
            .map_err(|error| format!("load {subject}: {error}"))
            .map(Option::flatten)
    }

    fn ensure_ui_state(&self) -> Result<(), String> {
        self.connection
            .execute("INSERT OR IGNORE INTO ui_state(id) VALUES(1)", [])
            .map(|_| ())
            .map_err(|error| format!("ensure ui_state: {error}"))
    }

    pub fn load_repository_backend_preferences(&self) -> Result<BTreeMap<PathBuf, String>, String> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT path, repository_backend FROM projects
                  WHERE repository_backend IS NOT NULL
                  ORDER BY deleted_at IS NOT NULL, added_ms, path",
            )
            .map_err(|error| format!("load repository backend preferences: {error}"))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| format!("query repository backend preferences: {error}"))?;
        let mut preferences = BTreeMap::new();
        for row in rows {
            let (path, backend) = row.map_err(|error| error.to_string())?;
            preferences
                .entry(crate::sessions::normalize_session_path(Path::new(&path)))
                .or_insert(backend);
        }
        validate_repository_backend_preferences(&preferences)?;
        Ok(preferences)
    }

    pub fn save_repository_backend_preferences(
        &self,
        preferences: &BTreeMap<PathBuf, String>,
    ) -> Result<(), String> {
        validate_repository_backend_preferences(preferences)?;
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|error| format!("start repository backend preferences: {error}"))?;
        transaction
            .execute("UPDATE projects SET repository_backend=NULL", [])
            .map_err(|error| format!("clear repository backend preferences: {error}"))?;
        for (project, backend) in preferences {
            let project_id = ensure_project(&transaction, project, u64_to_i64(now_ms()))?;
            transaction
                .execute(
                    "UPDATE projects SET repository_backend=?2 WHERE id=?1",
                    params![project_id, backend],
                )
                .map_err(|error| {
                    format!(
                        "save repository backend preference for {}: {error}",
                        project.display()
                    )
                })?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit repository backend preferences: {error}"))
    }
}

fn validate_harness_profiles(profiles: &[crate::agents::HarnessProfile]) -> Result<(), String> {
    let mut ids = std::collections::HashSet::new();
    let mut names = std::collections::HashSet::new();
    for profile in profiles {
        profile.validate()?;
        if !ids.insert(&profile.id) {
            return Err(format!("duplicate harness profile ID: {}", profile.id));
        }
        if !names.insert(profile.name.to_lowercase()) {
            return Err(format!("duplicate harness profile name: {}", profile.name));
        }
    }
    Ok(())
}

fn normalize_configuration_catalogs(
    catalogs: Vec<CachedConfigurationCatalog>,
) -> Vec<CachedConfigurationCatalog> {
    let mut indexes = BTreeMap::new();
    let mut normalized = Vec::with_capacity(catalogs.len());
    for mut catalog in catalogs {
        catalog.project = crate::sessions::normalize_session_path(&catalog.project);
        let key = (
            catalog.harness,
            catalog.profile_id.clone(),
            catalog.project.clone(),
        );
        if let Some(index) = indexes.get(&key) {
            normalized[*index] = catalog;
        } else {
            indexes.insert(key, normalized.len());
            normalized.push(catalog);
        }
    }
    normalized
}

fn validate_repository_backend_preferences(
    preferences: &BTreeMap<PathBuf, String>,
) -> Result<(), String> {
    for (project, backend) in preferences {
        if !project.is_absolute() {
            return Err(format!(
                "repository backend preference project path is not absolute: {}",
                project.display()
            ));
        }
        if !REPOSITORY_BACKENDS.contains(&backend.as_str()) {
            return Err(format!(
                "unknown repository backend preference for {}: {backend}",
                project.display()
            ));
        }
    }
    Ok(())
}

impl StateStore {
    pub fn load_panel_layout(&self) -> Result<Option<PanelLayout>, String> {
        self.load_meta_value("panel_layout", "panel layout")?
            .map(|value| {
                serde_json::from_str(&value)
                    .map_err(|error| format!("decode panel layout: {error}"))
            })
            .transpose()
    }

    pub fn save_panel_layout(&self, layout: &PanelLayout) -> Result<(), String> {
        let json = serde_json::to_string(layout)
            .map_err(|error| format!("encode panel layout: {error}"))?;
        self.connection.execute(
            "INSERT INTO meta(key,value) VALUES('panel_layout',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        ).map_err(|error| format!("save panel layout: {error}"))?;
        Ok(())
    }

    pub fn load_font_families(&self) -> Result<FontFamilies, String> {
        self.load_meta_value("font_families", "font families")?
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| format!("decode font families: {error}"))
    }

    pub fn save_font_families(&self, fonts: &FontFamilies) -> Result<(), String> {
        let json = serde_json::to_string(fonts)
            .map_err(|error| format!("encode font families: {error}"))?;
        self.connection.execute(
            "INSERT INTO meta(key,value) VALUES('font_families',?1) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [json],
        ).map_err(|error| format!("save font families: {error}"))?;
        Ok(())
    }

    pub fn load_theme_css(&self) -> Result<Option<String>, String> {
        self.load_meta_value("theme_css", "themes")
    }

    pub fn save_theme_settings(&self, css: &str, selected: &str) -> Result<(), String> {
        let transaction = self
            .connection
            .unchecked_transaction()
            .map_err(|error| format!("start theme save: {error}"))?;
        for (key, value) in [("theme_css", css), ("theme_selected", selected)] {
            transaction.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                params![key, value],
            ).map_err(|error| format!("save themes: {error}"))?;
        }
        transaction
            .commit()
            .map_err(|error| format!("commit themes: {error}"))
    }

    pub fn load_active_theme(&self) -> Result<Option<String>, String> {
        self.load_meta_value("theme_selected", "active theme")
    }

    fn load_meta_value(&self, key: &str, subject: &str) -> Result<Option<String>, String> {
        self.connection
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .map_err(|error| format!("load {subject}: {error}"))
    }

    fn load_sidebar_setting<T: DeserializeOwned>(
        &self,
        key: &str,
        name: &str,
    ) -> Result<Option<T>, String> {
        self.load_meta_value(key, name)?
            .map(|json| {
                serde_json::from_str(&json).map_err(|error| format!("decode {name}: {error}"))
            })
            .transpose()
    }

    pub fn load_session_folders(&self) -> Result<sessions::SessionFolders, String> {
        let mut folders = self
            .load_sidebar_setting::<sessions::SessionFolders>("session_folders", "session folders")?
            .unwrap_or_default();
        folders.separate_project_groups();
        Ok(folders)
    }

    pub fn save_session_folders(&self, folders: &sessions::SessionFolders) -> Result<(), String> {
        session_state::save_sidebar_setting(
            &self.connection,
            "session_folders",
            "session folders",
            folders,
        )
    }

    pub fn load_dismissed_session_store_migrations(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, String> {
        let Some(json) = self.load_meta_value(
            "dismissed_session_store_migrations",
            "dismissed session store migrations",
        )?
        else {
            return Ok(std::collections::BTreeSet::new());
        };
        serde_json::from_str(&json)
            .map_err(|error| format!("decode dismissed session store migrations: {error}"))
    }

    pub fn dismiss_session_store_migration(&self, migration_id: &str) -> Result<(), String> {
        let mut dismissed = self.load_dismissed_session_store_migrations()?;
        if !dismissed.insert(migration_id.to_owned()) {
            return Ok(());
        }
        let json = serde_json::to_string(&dismissed)
            .map_err(|error| format!("encode dismissed session store migrations: {error}"))?;
        self.connection
            .execute(
                "INSERT INTO meta(key,value) VALUES('dismissed_session_store_migrations',?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [json],
            )
            .map_err(|error| format!("save dismissed session store migrations: {error}"))?;
        Ok(())
    }
}
