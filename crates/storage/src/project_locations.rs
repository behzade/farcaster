use super::*;
use sha2::{Digest, Sha256};
use std::process::Command;

#[derive(Clone, Debug)]
pub struct ProjectLocation {
    pub uid: [u8; 16],
    pub name: String,
    pub default_path: PathBuf,
    pub is_default: bool,
    pub remote: bool,
    pub supports_worktrees: bool,
    pub new_directory: bool,
    pub mode_revision: i64,
}

pub(super) fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .output()
        .map_err(|e| format!("Run git: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim_end_matches('\n').to_owned())
        .map_err(|e| e.to_string())
}

pub(super) fn worktree_paths(list: &str) -> impl Iterator<Item = PathBuf> + '_ {
    list.split('\0')
        .filter_map(|line| line.strip_prefix("worktree "))
        .map(|path| sessions::normalize_session_path(Path::new(path)))
}

fn remote_key(value: &str) -> Option<String> {
    let scp = !value.contains("://");
    let (url, relative) = if scp {
        let (host, path) = value.split_once(':')?;
        if host.contains('/') || host.is_empty() || path.contains('\\') {
            return None;
        }
        (
            url::Url::parse(&format!("ssh://{host}/{}", path.trim_start_matches('/'))).ok()?,
            !path.starts_with('/'),
        )
    } else {
        (url::Url::parse(value).ok()?, false)
    };
    if !matches!(url.scheme(), "ssh" | "git" | "http" | "https") {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port().filter(|p| !(url.scheme() == "ssh" && *p == 22));
    let path = url
        .path()
        .trim_matches('/')
        .strip_suffix(".git")
        .unwrap_or(url.path().trim_matches('/'));
    if path.is_empty() {
        return None;
    }
    let host = port.map_or(host.clone(), |p| format!("{host}:{p}"));
    // These services use a shared git account and the same repo namespace over HTTPS.
    let hosted_ssh = matches!(host.as_str(), "github.com" | "gitlab.com" | "bitbucket.org")
        && url.username() == "git";
    if url.scheme() == "ssh" && !hosted_ssh {
        let user = url.username();
        let separator = if relative { ":" } else { "/" };
        return Some(format!("ssh://{user}@{host}{separator}{path}"));
    }
    Some(format!("{host}/{path}"))
}

fn dir_remote_name(remote: &str) -> Option<String> {
    let path = remote.trim_end_matches('/').rsplit(['/', ':']).next()?;
    Some(path.strip_suffix(".git").unwrap_or(path).to_owned())
}

type RemoteIdentity = ([u8; 16], String);

fn remote_identity(dir: &Path) -> Result<Option<RemoteIdentity>, String> {
    let remote = match git(dir, &["remote", "get-url", "origin"]) {
        Ok(url) => url,
        Err(error) => {
            let names = git(dir, &["remote"])?;
            if names.lines().any(|name| name == "origin") {
                return Err(error);
            }
            if names.lines().count() != 1 {
                return Ok(None);
            }
            git(dir, &["remote", "get-url", &names])?
        }
    };
    let Some(key) = remote_key(&remote) else {
        return Ok(None);
    };
    let hash = Sha256::digest(format!("farcaster/project/remote/v1\0{key}").as_bytes());
    Ok(hash[..16].try_into().ok().zip(dir_remote_name(&key)))
}

fn git_common_dir(path: &Path, known: Option<&ProjectLocation>) -> Result<Option<PathBuf>, String> {
    let output = match git(
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--is-inside-work-tree",
        ],
    ) {
        Ok(output) => output,
        // Plain directories are valid projects. A failed Git check on a saved
        // checkout must not replace its identity or discard worktree settings.
        Err(error)
            if known.is_some_and(|p| p.remote || p.supports_worktrees)
                || path.join(".git").exists() =>
        {
            return Err(error);
        }
        Err(_) => return Ok(None),
    };
    output
        .strip_suffix("\ntrue")
        .map(|dir| {
            Path::new(dir)
                .canonicalize()
                .map_err(|error| error.to_string())
        })
        .transpose()
}

fn location(
    row: &rusqlite::Row<'_>,
    path: &Path,
    supports_worktrees: bool,
) -> rusqlite::Result<ProjectLocation> {
    let default_path = sessions::normalize_session_path(Path::new(&row.get::<_, String>(2)?));
    let new_directory: bool = row.get(3)?;
    Ok(ProjectLocation {
        is_default: path == default_path,
        uid: row.get(0)?,
        name: row.get(1)?,
        default_path,
        supports_worktrees,
        // Keep the stored preference so it can apply if this folder becomes a Git checkout.
        new_directory: supports_worktrees && new_directory,
        mode_revision: row.get(4)?,
        remote: row.get(5)?,
    })
}

pub(super) fn repository_allowed(conn: &Connection, path: &Path) -> bool {
    conn.path()
        .map(Path::new)
        .and_then(Path::parent)
        .is_some_and(|parent| {
            projects::repository_execution_allowed(&parent.join("project-trust.json"), path)
                .unwrap_or(false)
        })
}

struct Checkout {
    allowed: bool,
    common: Option<PathBuf>,
    default_path: PathBuf,
    remote: Option<RemoteIdentity>,
}

fn worktree_project(
    conn: &Connection,
    checkout: &Path,
    common: &Path,
    list: &str,
) -> Result<(PathBuf, Option<RemoteIdentity>), String> {
    // Registration and directory discovery must agree even when Git stores
    // the remote in the main worktree's own configuration.
    let main = worktree_paths(list)
        .next()
        .filter(|p| p.is_dir() && p != common)
        .unwrap_or_else(|| checkout.to_owned());
    let remote = if repository_allowed(conn, &main) {
        remote_identity(&main)?
    } else {
        None
    };
    Ok((main, remote))
}

fn inspect_checkout(
    conn: &Connection,
    path: &Path,
    known: Option<&ProjectLocation>,
) -> Result<Checkout, String> {
    let allowed = path.is_dir() && repository_allowed(conn, path);
    let common = if allowed {
        git_common_dir(path, known)?
    } else {
        None
    };
    let (default_path, remote) = if let Some(root) = &common {
        let list = git(path, &["worktree", "list", "--porcelain", "-z"])?;
        worktree_project(conn, path, root, &list)?
    } else {
        (path.to_owned(), None)
    };
    Ok(Checkout {
        allowed,
        common,
        default_path,
        remote,
    })
}

fn valid_default(
    conn: &Connection,
    path: &Path,
    record: &ProjectLocation,
    candidate: &Path,
) -> bool {
    if !candidate.is_dir() {
        return false;
    }
    if candidate == path || !repository_allowed(conn, candidate) {
        return true;
    }
    if record.remote {
        return matches!(remote_identity(candidate), Ok(Some((uid, _))) if uid == record.uid);
    }
    !record.supports_worktrees || matches!(git_common_dir(candidate, Some(record)), Ok(Some(_)))
}

fn repair_missing_default(
    conn: &Connection,
    path: &Path,
    mut record: ProjectLocation,
) -> Result<ProjectLocation, String> {
    if valid_default(conn, path, &record, &record.default_path) {
        return Ok(record);
    }
    let mut candidates = conn.prepare(
        "SELECT p.path FROM projects p JOIN project_locations l ON l.location_id=p.id
         JOIN project_roots r ON r.path=l.root_path WHERE r.project_uid=?1 AND p.deleted_at IS NULL
         AND NOT EXISTS (SELECT 1 FROM managed_worktrees w WHERE p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/')
         ORDER BY p.id"
    ).map_err(|e|e.to_string())?;
    for candidate in candidates
        .query_map([record.uid], |r| r.get::<_, String>(0))
        .map_err(|e| e.to_string())?
    {
        let candidate = PathBuf::from(candidate.map_err(|e| e.to_string())?);
        if valid_default(conn, path, &record, &candidate) {
            conn.execute(
                "UPDATE project_identities SET default_path=?2 WHERE uid=?1",
                params![record.uid, candidate.to_string_lossy()],
            )
            .map_err(|e| e.to_string())?;
            record.is_default = candidate == path;
            record.default_path = candidate;
            break;
        }
    }
    Ok(record)
}

fn reconcile_project_identity(
    tx: &Transaction<'_>,
    old: [u8; 16],
    uid: [u8; 16],
    preserve_default: bool,
) -> Result<(), String> {
    let (provisional,remaining):(bool,bool)=tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_identity_aliases WHERE previous_uid=?1 AND project_uid=?1),
                EXISTS(SELECT 1 FROM project_roots WHERE project_uid=?1)",[old],|r|Ok((r.get(0)?,r.get(1)?))
    ).map_err(|e|e.to_string())?;
    if remaining {
        tx.execute("UPDATE project_identities SET default_path=COALESCE((
            SELECT p.path FROM projects p JOIN project_locations l ON l.location_id=p.id JOIN project_roots r ON r.path=l.root_path
            WHERE r.project_uid=?1 AND NOT EXISTS (SELECT 1 FROM managed_worktrees w WHERE p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/')
            ORDER BY p.deleted_at IS NOT NULL,p.id LIMIT 1
        ),default_path) WHERE uid=?1 AND NOT EXISTS (SELECT 1 FROM projects p JOIN project_locations l ON l.location_id=p.id
            JOIN project_roots r ON r.path=l.root_path WHERE r.project_uid=?1 AND p.path=default_path)",[old]).map_err(|e|e.to_string())?;
        return Ok(());
    }
    if provisional {
        tx.execute(
            "UPDATE project_identities AS target SET (new_directory,mode_revision) =
            (SELECT new_directory,mode_revision FROM project_identities WHERE uid=?2)
            WHERE uid=?1 AND EXISTS (SELECT 1 FROM project_identities p WHERE p.uid=?2
            AND (p.mode_revision,p.new_directory) > (target.mode_revision,target.new_directory))",
            params![uid, old],
        )
        .map_err(|e| e.to_string())?;
        if preserve_default {
            tx.execute("UPDATE project_identities SET default_path=(SELECT default_path FROM project_identities WHERE uid=?2)
                WHERE uid=?1 AND EXISTS(SELECT 1 FROM project_identities i JOIN projects p ON p.path=i.default_path
                JOIN project_locations l ON l.location_id=p.id JOIN project_roots r ON r.path=l.root_path WHERE i.uid=?2 AND r.project_uid=?1)",
                params![uid,old]).map_err(|e|e.to_string())?;
        }
        tx.execute(
            "UPDATE project_identity_aliases SET project_uid=?1 WHERE project_uid=?2",
            params![uid, old],
        )
        .map_err(|e| e.to_string())?;
    } else {
        tx.execute(
            "DELETE FROM project_identity_aliases WHERE project_uid=?1",
            [old],
        )
        .map_err(|e| e.to_string())?;
    }
    tx.execute("DELETE FROM project_identities WHERE uid=?1", [old])
        .map_err(|e| e.to_string())?;
    Ok(())
}

impl StateStore {
    pub fn known_project_location(&self, path: &Path) -> Result<Option<ProjectLocation>, String> {
        Ok(self.known_project_locations(&[path])?.remove(path))
    }

    fn known_project_locations(
        &self,
        paths: &[impl AsRef<Path>],
    ) -> Result<BTreeMap<PathBuf, ProjectLocation>, String> {
        if paths.is_empty() {
            return Ok(BTreeMap::new());
        }
        let names = paths
            .iter()
            .map(|p| p.as_ref().to_string_lossy())
            .collect::<Vec<_>>();
        let names = serde_json::to_string(&names).map_err(|e| e.to_string())?;
        let mut stmt = self.connection.prepare_cached(
            "SELECT i.uid,i.name,i.default_path,i.new_directory,i.mode_revision,
                    NOT EXISTS(SELECT 1 FROM project_identity_aliases a
                               WHERE a.previous_uid=i.uid AND a.project_uid=i.uid),
                    l.root_path!=p.path,requested.key
             FROM json_each(?1) requested CROSS JOIN projects p ON p.path=requested.value
             JOIN project_locations l ON l.location_id=p.id
             JOIN project_roots r ON r.path=l.root_path JOIN project_identities i ON i.uid=r.project_uid",
        ).map_err(|e| format!("prepare project locations: {e}"))?;
        stmt.query_map([names], |row| {
            let path = paths[row.get::<_, usize>(7)?].as_ref();
            Ok((path.to_owned(), location(row, path, row.get(6)?)?))
        })
        .map_err(|e| format!("query project locations: {e}"))?
        .collect::<rusqlite::Result<_>>()
        .map_err(|e| format!("read project locations: {e}"))
    }

    /// Refresh trust, remotes and defaults. Omit checkouts that Git cannot
    /// inspect, leaving their saved identities intact for the next refresh.
    pub fn catalog_project_locations<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a PathBuf>,
    ) -> Result<BTreeMap<PathBuf, ProjectLocation>, String> {
        self.project_locations_for(paths, true)
    }

    /// History can outlive a checkout. Reuse its saved labels without running Git.
    pub fn history_project_locations<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a PathBuf>,
    ) -> Result<BTreeMap<PathBuf, ProjectLocation>, String> {
        self.project_locations_for(paths, false)
    }

    fn project_locations_for<'a>(
        &mut self,
        paths: impl IntoIterator<Item = &'a PathBuf>,
        refresh: bool,
    ) -> Result<BTreeMap<PathBuf, ProjectLocation>, String> {
        let paths = paths.into_iter().collect::<std::collections::BTreeSet<_>>();
        let normalized = paths
            .iter()
            .map(|p| sessions::normalize_session_path(p))
            .collect::<Vec<_>>();
        let mut known = self.known_project_locations(&normalized)?;
        let before = self.connection.total_changes();
        let mut unavailable = Vec::new();
        for path in normalized.iter().collect::<std::collections::BTreeSet<_>>() {
            if !refresh && known.contains_key(path) {
                continue;
            }
            if !path.is_dir() {
                continue;
            }
            let saved = known.get(path);
            match inspect_checkout(&self.connection, path, saved) {
                Ok(checkout) => {
                    self.resolve_project_location(path.clone(), saved, checkout)?;
                }
                Err(error) => {
                    log::warn!("Skip unavailable checkout {}: {error}", path.display());
                    unavailable.push(path);
                }
            }
        }
        if self.connection.total_changes() != before {
            // Discovering a worktree can also relink a previously known checkout.
            known = self.known_project_locations(&normalized)?;
        }
        for path in unavailable {
            known.remove(path);
        }
        Ok(paths
            .into_iter()
            .zip(normalized)
            .filter_map(|(path, key)| {
                known
                    .get(&key)
                    .map(|location| (path.clone(), location.clone()))
            })
            .collect())
    }

    pub fn project_location(&mut self, path: &Path) -> Result<ProjectLocation, String> {
        let path = sessions::normalize_session_path(path);
        let known = self.known_project_location(&path)?;
        let checkout = inspect_checkout(&self.connection, &path, known.as_ref())?;
        self.resolve_project_location(path, known.as_ref(), checkout)
    }

    fn resolve_project_location(
        &mut self,
        path: PathBuf,
        known: Option<&ProjectLocation>,
        checkout: Checkout,
    ) -> Result<ProjectLocation, String> {
        let Checkout {
            allowed,
            common,
            default_path,
            remote: candidate,
        } = checkout;
        if !allowed && let Some(known) = known {
            if known.default_path.is_dir() {
                return Ok(known.clone());
            }
            let tx = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            let current=tx.query_row("SELECT uid,name,default_path,new_directory,mode_revision,NOT EXISTS(SELECT 1 FROM project_identity_aliases WHERE previous_uid=?1 AND project_uid=?1) FROM project_identities WHERE uid=?1",[known.uid],|row|location(row,&path,known.supports_worktrees)).map_err(|e|e.to_string())?;
            let record = repair_missing_default(&tx, &path, current)?;
            tx.commit().map_err(|e| e.to_string())?;
            return Ok(record);
        }
        if !allowed && !path.is_dir() {
            return Err(format!(
                "Project directory is unavailable: {}",
                path.display()
            ));
        }
        let root = common.as_deref().unwrap_or(&path);
        // A launch must recheck Git even for a known directory. Only reserve the
        // writer if the checkout, its main worktree or the saved default needs repair.
        if let Some(record) = known
            && candidate.as_ref().map(|(uid, _)| *uid) == record.remote.then_some(record.uid)
            && valid_default(&self.connection, &path, record, &record.default_path)
            && self
                .connection
                .query_row(
                    "SELECT COUNT(*)=CASE WHEN ?1=?2 THEN 1 ELSE 2 END
                 FROM projects p JOIN project_locations l ON l.location_id=p.id
                 JOIN project_roots r ON r.path=l.root_path
                 WHERE p.path IN (?1,?2) AND r.path=?3 AND r.project_uid=?4",
                    params![
                        path.to_string_lossy(),
                        default_path.to_string_lossy(),
                        root.to_string_lossy(),
                        record.uid
                    ],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|error| format!("verify project locations: {error}"))?
        {
            return Ok(record.clone());
        }
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let root = root.to_string_lossy();
        let root_uid: Option<[u8; 16]> = tx
            .query_row(
                "SELECT project_uid FROM project_roots WHERE path=?1",
                [root.as_ref()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let mut old_roots = Vec::new();
        for member in [&default_path, &path] {
            let prior:Option<(String,[u8;16])>=tx.query_row(
                "SELECT r.path,r.project_uid FROM projects p JOIN project_locations l ON l.location_id=p.id
                 JOIN project_roots r ON r.path=l.root_path WHERE p.path=?1",
                 [member.to_string_lossy().as_ref()],|r|Ok((r.get(0)?,r.get(1)?))
            ).optional().map_err(|e|e.to_string())?;
            if let Some(prior) = prior
                && !old_roots.contains(&prior)
            {
                old_roots.push(prior);
            }
        }
        let mut previous = root_uid.or_else(|| old_roots.first().map(|(_, uid)| *uid));
        if candidate.is_none()
            && allowed
            && repository_allowed(&tx, &default_path)
            && let Some(id) = previous
        {
            let local: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM project_identity_aliases WHERE previous_uid=?1 AND project_uid=?1)",[id],|r|r.get(0)).map_err(|e|e.to_string())?;
            if !local {
                previous = None;
            }
        }
        let new_local_identity = previous.is_none() && candidate.is_none();
        let (uid, name) = match candidate {
            Some(identity) => identity,
            None => {
                let uid = match previous {
                    Some(uid) => uid,
                    None => tx
                        .query_row("SELECT randomblob(16)", [], |r| r.get(0))
                        .map_err(|e| e.to_string())?,
                };
                (
                    uid,
                    default_path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                )
            }
        };
        let inserted = tx
            .execute(
                "INSERT OR IGNORE INTO project_identities(uid,name,default_path) VALUES(?1,?2,?3)",
                params![uid, name, default_path.to_string_lossy()],
            )
            .map_err(|e| e.to_string())?
            > 0;
        tx.execute("INSERT INTO project_roots VALUES(?1,?2) ON CONFLICT(path) DO UPDATE SET project_uid=excluded.project_uid WHERE project_uid!=excluded.project_uid",
            params![root.as_ref(),uid]).map_err(|e|e.to_string())?;
        for member in [&default_path, &path] {
            let member_path = member.to_string_lossy();
            if common.is_some() && root != member_path {
                // Relink any paths recorded while this checkout was still a plain folder.
                tx.execute(
                    "UPDATE project_locations SET root_path=?1 WHERE root_path=?2",
                    params![root.as_ref(), member_path.as_ref()],
                )
                .map_err(|e| e.to_string())?;
            }
            let id = ensure_project(&tx, member, u64_to_i64(now_ms()))?;
            tx.execute("INSERT INTO project_locations VALUES(?1,?2) ON CONFLICT(location_id) DO UPDATE SET root_path=excluded.root_path WHERE root_path!=excluded.root_path",
                params![id,root.as_ref()]).map_err(|e|e.to_string())?;
        }
        for (old_root, _) in &old_roots {
            tx.execute("DELETE FROM project_roots WHERE path=?1 AND NOT EXISTS (SELECT 1 FROM project_locations WHERE root_path=?1)",
                [old_root]).map_err(|e|e.to_string())?;
        }
        if new_local_identity {
            tx.execute("INSERT INTO project_identity_aliases VALUES(?1,?1)", [uid])
                .map_err(|e| e.to_string())?;
        }
        let previous_ids: std::collections::BTreeSet<_> = root_uid
            .into_iter()
            .chain(old_roots.into_iter().map(|(_, id)| id))
            .filter(|id| *id != uid)
            .collect();
        for old in previous_ids {
            reconcile_project_identity(
                &tx,
                old,
                uid,
                inserted
                    && known.is_none_or(|l| {
                        l.uid != old || l.default_path != path || path == default_path
                    }),
            )?;
        }
        let record = tx.query_row("SELECT uid,name,default_path,new_directory,mode_revision,NOT EXISTS(SELECT 1 FROM project_identity_aliases WHERE previous_uid=?1 AND project_uid=?1) FROM project_identities WHERE uid=?1",[uid],|row|location(row,&path,common.is_some())).map_err(|e|e.to_string())?;
        let record = repair_missing_default(&tx, &path, record)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(record)
    }

    pub fn previous_project_ids(&self, uid: [u8; 16]) -> Result<Vec<[u8; 16]>, String> {
        let mut stmt = self
            .connection
            .prepare("SELECT previous_uid FROM project_identity_aliases WHERE project_uid=?1 AND previous_uid!=project_uid")
            .map_err(|e| e.to_string())?;
        stmt.query_map([uid], |r| r.get(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn set_default_directory(&mut self, uid: [u8; 16], path: &Path) -> Result<(), String> {
        let path = path.canonicalize().map_err(|e| e.to_string())?;
        if !path.is_dir() || self.project_location(&path)?.uid != uid {
            return Err("Choose a directory from this project.".into());
        }
        let changed=self.connection.execute(
            "UPDATE project_identities SET default_path=?2 WHERE uid=?1 AND NOT EXISTS
             (SELECT 1 FROM managed_worktrees w WHERE ?2=w.path OR substr(?2,1,length(w.path)+1)=w.path||'/')",
            params![uid,path.to_string_lossy()]
        ).map_err(|e|e.to_string())?;
        if changed == 0 {
            return Err("A temporary Farcaster worktree cannot be the default.".into());
        }
        Ok(())
    }

    pub fn set_project_mode(
        &self,
        uid: [u8; 16],
        new_directory: bool,
        revision: i64,
    ) -> Result<(), String> {
        self.connection.execute("UPDATE project_identities SET new_directory=?2,mode_revision=?3 WHERE uid=?1 AND (mode_revision < ?3 OR (mode_revision=?3 AND new_directory < ?2))",
            params![uid,new_directory,revision]).map(|_|()).map_err(|e|e.to_string())
    }

    pub fn available_project_directories(
        &mut self,
        location: &ProjectLocation,
    ) -> Result<Vec<PathBuf>, String> {
        self.available_directories(location, true)
    }

    pub fn available_default_directories(
        &mut self,
        location: &ProjectLocation,
    ) -> Result<Vec<PathBuf>, String> {
        self.available_directories(location, false)
    }

    fn available_directories(
        &self,
        location: &ProjectLocation,
        include_managed: bool,
    ) -> Result<Vec<PathBuf>, String> {
        let mut roots = self
            .connection
            .prepare(
                "SELECT l.root_path,p.path FROM project_locations l
             JOIN project_roots r ON r.path=l.root_path JOIN projects p ON p.id=l.location_id
             WHERE r.project_uid=?1 AND p.deleted_at IS NULL ORDER BY l.root_path,p.id",
            )
            .map_err(|error| error.to_string())?;
        let roots = roots
            .query_map([location.uid], |row| {
                Ok((
                    PathBuf::from(row.get::<_, String>(0)?),
                    PathBuf::from(row.get::<_, String>(1)?),
                ))
            })
            .map_err(|error| error.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| error.to_string())?;
        let registered: HashSet<_> = roots.iter().map(|(root, _)| root.clone()).collect();
        let mut paths = Vec::new();
        let mut listed = HashSet::new();
        let mut discovered = Vec::new();
        let mut unavailable = HashSet::new();
        for (root, checkout) in roots {
            if !checkout.is_dir() {
                continue;
            }
            // Plain directories use their own path as the root. A registered
            // Git checkout must still be readable to appear as a launch target.
            if root != checkout && repository_allowed(&self.connection, &checkout) {
                // A linked worktree's own .git file can break or point to another
                // clone. Discover worktrees once per current, verified root.
                let root = if checkout.join(".git") == root && root.is_dir() {
                    root
                } else if let Ok(Some(dir)) = git_common_dir(&checkout, Some(location))
                    && registered.contains(&dir)
                {
                    dir
                } else {
                    unavailable.insert(checkout);
                    continue;
                };
                if !listed.contains(&root) {
                    let Ok(list) = git(&checkout, &["worktree", "list", "--porcelain", "-z"])
                    else {
                        unavailable.insert(checkout);
                        continue;
                    };
                    if location.remote
                        && registered.len() > 1
                        && !matches!(
                            worktree_project(&self.connection, &checkout, &root, &list),
                            Ok((_, Some((uid, _)))) if uid == location.uid
                        )
                    {
                        unavailable.insert(checkout);
                        continue;
                    }
                    listed.insert(root);
                    discovered.extend(worktree_paths(&list).filter(|path| path.is_dir()));
                }
            }
            paths.push(checkout);
        }
        let managed = self.managed_worktree_roots()?;
        // A registered chat directory already represents its managed checkout.
        discovered.retain(|path| {
            !managed.contains(path)
                || !paths
                    .iter()
                    .any(|registered| registered != path && registered.starts_with(path))
        });
        paths.extend(discovered);
        let mut excluded = self
            .connection
            .prepare("SELECT path FROM projects WHERE deleted_at IS NOT NULL")
            .map_err(|error| error.to_string())?;
        for path in excluded
            .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(|error| error.to_string())?
        {
            unavailable.insert(path.map_err(|error| error.to_string())?);
        }
        paths.retain(|p| {
            !unavailable.contains(p)
                && (include_managed || !p.ancestors().any(|parent| managed.contains(parent)))
        });
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    fn managed_worktree_roots(&self) -> Result<HashSet<PathBuf>, String> {
        let mut managed = self
            .connection
            .prepare("SELECT path FROM managed_worktrees")
            .map_err(|error| error.to_string())?;
        managed
            .query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))
            .map_err(|error| error.to_string())?
            .collect::<Result<HashSet<_>, _>>()
            .map_err(|error| error.to_string())
    }
}

#[cfg(test)]
#[path = "project_locations_tests.rs"]
mod tests;
