use super::project_locations::{git, repository_allowed};
use super::*;
use sha2::{Digest, Sha256};

struct Worktree {
    owner_database: String,
    source: PathBuf,
    path: PathBuf,
    base: String,
    branch: String,
    removed: bool,
}

fn require_project_directory(source: &Path, revision: &str, relative: &Path) -> Result<(), String> {
    if relative.as_os_str().is_empty() {
        return Ok(());
    }
    let relative = relative.to_str().ok_or("Invalid project path")?;
    let object = format!("{revision}:{relative}");
    if git(source, &["cat-file", "-t", &object]).as_deref() != Ok("tree") {
        return Err(format!(
            "The checkout does not contain the project directory {relative}. Commit the directory or choose another project directory."
        ));
    }
    Ok(())
}

fn is_project_directory(path: &Path) -> bool {
    path.is_dir() && path.canonicalize().ok().as_deref() == Some(path)
}

impl Worktree {
    fn registered(&self) -> Result<bool, String> {
        let listing = git(&self.source, &["worktree", "list", "--porcelain", "-z"])?;
        Ok(listing
            .split('\0')
            .filter_map(|line| line.strip_prefix("worktree "))
            .any(|p| Path::new(p) == self.path))
    }

    fn active_sessions(&self, conn: &Connection) -> Result<bool, String> {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions s JOIN projects p ON p.id=s.project_id
             WHERE s.archived_at IS NULL AND (p.path=?1 OR substr(p.path,1,length(?1)+1)=?1||'/'))",
            [self.path.to_string_lossy().as_ref()],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())
    }

    fn can_remove(&self) -> Result<bool, String> {
        let head = git(&self.path, &["rev-parse", "HEAD"])?;
        if head != self.base
            && git(
                &self.source,
                &["merge-base", "--is-ancestor", &head, "HEAD"],
            )
            .is_err()
        {
            return Ok(false);
        }
        let git_dir = PathBuf::from(git(&self.path, &["rev-parse", "--absolute-git-dir"])?);
        if [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "BISECT_START",
            "rebase-apply",
            "rebase-merge",
            "sequencer",
        ]
        .iter()
        .any(|name| git_dir.join(name).exists())
        {
            return Ok(false);
        }
        let index = git(&self.path, &["ls-files", "-v", "-z"])?;
        if index
            .split('\0')
            .any(|entry| !entry.is_empty() && !entry.starts_with("H "))
        {
            return Ok(false);
        }
        Ok(git(
            &self.path,
            &[
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=all",
                "--ignore-submodules=none",
            ],
        )?
        .is_empty())
    }

    fn remove(&self) -> Result<(), String> {
        git(
            &self.source,
            &[
                "worktree",
                "remove",
                "--",
                self.path.to_str().ok_or("Invalid worktree path")?,
            ],
        )?;
        Ok(())
    }

    fn verify(&self) -> Result<(), String> {
        if self.path.canonicalize().ok().as_ref() != Some(&self.path)
            || !self.registered()?
            || git(
                &self.path,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )? != git(
                &self.source,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )?
            || git(&self.path, &["symbolic-ref", "--short", "HEAD"])? != self.branch
        {
            return Err("The session worktree was moved or its branch changed. Choose its location explicitly.".into());
        }
        Ok(())
    }
}

fn read_worktree(conn: &Connection, key: &str) -> Result<Option<Worktree>, String> {
    conn.query_row(
        "SELECT source,path,base,branch,removed,owner_database FROM managed_worktrees WHERE draft_key=?1",
        [key], |row| Ok(Worktree {
            owner_database:row.get(5)?,source:PathBuf::from(row.get::<_,String>(0)?),
            path:PathBuf::from(row.get::<_,String>(1)?),base:row.get(2)?,branch:row.get(3)?,removed:row.get(4)?
        })
    ).optional().map_err(|error|error.to_string())
}

impl StateStore {
    pub fn session_worktree_base(&self, path: &Path) -> Result<Option<String>, String> {
        self.connection
            .query_row(
                "SELECT base FROM managed_worktrees WHERE removed=0
                 AND (?1=path OR substr(?1,1,length(path)+1)=path||'/')
                 ORDER BY length(path) DESC LIMIT 1",
                [path.to_string_lossy().as_ref()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| error.to_string())
    }

    pub(super) fn retire_archived_worktrees(&self, ids: &[i64]) {
        let result = (|| {
            let tx = Transaction::new_unchecked(&self.connection, TransactionBehavior::Immediate)
                .map_err(|e| e.to_string())?;
            for &id in ids {
                archive_worktree(&tx, id, true)?;
            }
            tx.commit().map_err(|e| e.to_string())
        })();
        if let Err(error) = result {
            log::warn!("Retained session worktree during archive: {error}");
        }
    }

    pub fn restore_archived_directory(&mut self, project: &Path) -> Result<(), String> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let candidate: Option<i64> = tx.query_row(
            "SELECT s.id FROM sessions s JOIN projects p ON p.id=s.project_id JOIN managed_worktrees w
             ON p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/' WHERE p.path=?1 AND s.archived_at IS NOT NULL AND w.owner_database=?2
             ORDER BY length(w.path) DESC LIMIT 1", params![project.to_string_lossy(), tx.path()], |row|row.get(0)
        ).optional().map_err(|e|e.to_string())?;
        if let Some(id) = candidate {
            archive_worktree(&tx, id, false)?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Release a checkout when a first send lost its draft before binding it.
    pub fn release_unused_worktree(&mut self, path: &Path) -> Result<(), String> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let key: Option<String> = tx
            .query_row(
                "SELECT draft_key FROM managed_worktrees
                 WHERE ?1=path OR substr(?1,1,length(path)+1)=path||'/'
                 ORDER BY length(path) DESC LIMIT 1",
                [path.to_string_lossy().as_ref()],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some(key) = key else { return Ok(()) };
        let tree = read_worktree(&tx, &key)?.ok_or("Missing worktree")?;
        if tx.path() != Some(&tree.owner_database)
            || !repository_allowed(&tx, &tree.source)
            || !is_project_directory(path)
            || !repository_allowed(&tx, path)
            || tree.active_sessions(&tx)?
            || tree.verify().is_err()
            || !tree.can_remove()?
        {
            return Ok(());
        }
        tree.remove()?;
        // Keep the reservation and branch for a later retry on this checkout.
        tx.execute(
            "UPDATE managed_worktrees SET removed=1 WHERE draft_key=?1",
            [key],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// The draft key owns one reservation across retries and concurrent clients.
    pub fn session_worktree(
        &mut self,
        source: &Path,
        key: &str,
        parent: &Path,
    ) -> Result<PathBuf, String> {
        self.reserve_session_worktree(source, key, key, parent)
    }

    pub fn reserve_session_worktree(
        &mut self,
        source: &Path,
        draft_id: &str,
        key: &str,
        parent: &Path,
    ) -> Result<PathBuf, String> {
        if !repository_allowed(&self.connection, source) {
            return Err("Trust this project before creating a worktree.".into());
        }
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let parent = parent.canonicalize().map_err(|e| e.to_string())?;
        let source = source.canonicalize().map_err(|e| e.to_string())?;
        let database = self
            .connection
            .path()
            .ok_or("Missing database path")?
            .to_owned();
        let hash = Sha256::digest(key.as_bytes());
        let slug = hash[..10]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let locks = parent.join(".locks");
        std::fs::create_dir_all(&locks).map_err(|e| e.to_string())?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(locks.join(&slug))
            .map_err(|e| e.to_string())?;
        lock.lock().map_err(|e| e.to_string())?;
        let started: bool=self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE client_key=?1 AND (submitted OR locator IS NOT NULL OR archived_at IS NOT NULL))",
            [draft_id],|row|row.get(0)
        ).map_err(|error|error.to_string())?;
        if started {
            return Err("This chat has already started.".into());
        }
        let source_root = PathBuf::from(git(&source, &["rev-parse", "--show-toplevel"])?);
        let source_root = source_root.canonicalize().map_err(|e| e.to_string())?;
        let relative = source
            .strip_prefix(&source_root)
            .map_err(|_| "The project directory is outside its Git checkout.")?;
        let tree = match read_worktree(&self.connection, key)? {
            Some(tree) => tree,
            None => {
                let path = parent.join(&slug);
                let branch = format!("farcaster/{slug}");
                if path.exists()
                    || git(
                        &source,
                        &["show-ref", "--verify", &format!("refs/heads/{branch}")],
                    )
                    .is_ok()
                {
                    return Err("The reserved worktree path or branch already exists.".into());
                }
                let base = git(&source, &["rev-parse", "--verify", "HEAD^{commit}"])?;
                require_project_directory(&source, &base, relative)?;
                self.connection.execute("INSERT INTO managed_worktrees(draft_key,source,path,base,branch,owner_database) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![key,source.to_string_lossy(),path.to_string_lossy(),base,branch,database]).map_err(|e|e.to_string())?;
                Worktree {
                    owner_database: database.clone(),
                    path,
                    source: source.clone(),
                    base,
                    branch,
                    removed: false,
                }
            }
        };
        if tree.owner_database != database {
            return Err("This worktree belongs to another Farcaster database.".into());
        }
        if tree.source != source {
            return Err("This draft already has a worktree on another checkout.".into());
        }
        let mut project = tree.path.clone();
        project.extend(relative.components());
        if !tree.path.exists() {
            let path = tree.path.to_str().ok_or("Invalid worktree path")?;
            let branch_ref = format!("refs/heads/{}", tree.branch);
            let reuse_branch = tree.removed
                || git(&source, &["rev-parse", "--verify", &branch_ref])
                    .ok()
                    .as_ref()
                    == Some(&tree.base);
            require_project_directory(
                &source,
                if reuse_branch {
                    &branch_ref
                } else {
                    &tree.base
                },
                relative,
            )?;
            if reuse_branch {
                git(&source, &["worktree", "add", "--", path, &tree.branch])?;
            } else {
                git(
                    &source,
                    &[
                        "worktree",
                        "add",
                        "-b",
                        &tree.branch,
                        "--",
                        path,
                        &tree.base,
                    ],
                )?;
            }
        }
        tree.verify()?;
        if !is_project_directory(&project) {
            return Err(format!(
                "The session worktree project directory is unavailable: {}",
                project.display()
            ));
        }
        self.connection
            .execute(
                "UPDATE managed_worktrees SET removed=0 WHERE draft_key=?1",
                [key],
            )
            .map_err(|e| e.to_string())?;
        Ok(project)
    }
}

/// Retire only a managed checkout with its original branch and commit and no
/// local files (including ignored files). Keep the branch for later restore.
pub(super) fn archive_worktree(
    tx: &Transaction<'_>,
    session: i64,
    archived: bool,
) -> Result<(), String> {
    let checkout: Option<(String, String)> = tx
        .query_row(
            "SELECT w.draft_key,p.path FROM sessions s JOIN projects p ON p.id=s.project_id
         JOIN managed_worktrees w ON p.path=w.path OR substr(p.path,1,length(w.path)+1)=w.path||'/'
         WHERE s.id=?1 ORDER BY length(w.path) DESC LIMIT 1",
            [session],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|error| error.to_string())?;
    let Some((key, project)) = checkout else {
        return Ok(());
    };
    let project = Path::new(&project);
    let tree = read_worktree(tx, &key)?.ok_or("Missing worktree")?;
    if tx.path() != Some(tree.owner_database.as_str()) {
        return Ok(());
    }
    if !repository_allowed(tx, &tree.source)
        || (tree.path.exists()
            && (!is_project_directory(project) || !repository_allowed(tx, project)))
    {
        return if archived {
            Ok(())
        } else {
            Err("Trust the source project and its checkout before restoring this chat.".into())
        };
    }
    if archived && !tree.removed {
        if tree.active_sessions(tx)?
            || !tree.path.is_dir()
            || tree.verify().is_err()
            || !tree.can_remove()?
        {
            return Ok(());
        }
        tree.remove()?;
    } else if !archived && !tree.path.exists() && !tree.registered()? {
        let relative = project
            .strip_prefix(&tree.path)
            .map_err(|_| "The project directory is outside its Git checkout.")?;
        require_project_directory(
            &tree.source,
            &format!("refs/heads/{}", tree.branch),
            relative,
        )?;
        git(
            &tree.source,
            &[
                "worktree",
                "add",
                "--",
                tree.path.to_str().ok_or("Invalid worktree path")?,
                &tree.branch,
            ],
        )?;
        if !is_project_directory(project) {
            return Err(format!(
                "The session worktree project directory is unavailable: {}",
                project.display()
            ));
        }
    } else if !archived {
        tree.verify()?;
    } else {
        return Ok(());
    }
    tx.execute(
        "UPDATE managed_worktrees SET removed=?2 WHERE draft_key=?1",
        params![key, archived],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}
