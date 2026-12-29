use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::path::Path;

use rusqlite::{Connection, OptionalExtension as _, Transaction, TransactionBehavior, params};

use crate::{
    contract::{EditAction, EditRequest, EditResult, IdempotencyReceipt, StoredProject},
    core::{Persistence, PersistenceError, TransactionMode, WorkGraphTransaction},
    project_store,
};

const SCHEMA_VERSION: &str = "4";

type PrepareWrite = fn(&Transaction<'_>) -> Result<(), String>;

pub struct SqliteAdapter<'a> {
    connection: ConnectionHandle<'a>,
    prepare_write: Option<PrepareWrite>,
}

enum ConnectionHandle<'a> {
    Owned(Connection),
    Borrowed(&'a mut Connection),
}

impl Deref for ConnectionHandle<'_> {
    type Target = Connection;

    fn deref(&self) -> &Connection {
        match self {
            Self::Owned(connection) => connection,
            Self::Borrowed(connection) => connection,
        }
    }
}

impl DerefMut for ConnectionHandle<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        match self {
            Self::Owned(connection) => connection,
            Self::Borrowed(connection) => connection,
        }
    }
}

impl SqliteAdapter<'static> {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PersistenceError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(error)?;
        }
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(10))?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "foreign_keys", true)?;
        migrate(&connection)?;
        Ok(Self {
            connection: ConnectionHandle::Owned(connection),
            prepare_write: None,
        })
    }
}

impl<'a> SqliteAdapter<'a> {
    pub fn initialize_connection(connection: &Connection) -> Result<(), PersistenceError> {
        migrate(connection)
    }

    pub fn borrow(connection: &'a mut Connection) -> Self {
        Self {
            connection: ConnectionHandle::Borrowed(connection),
            prepare_write: None,
        }
    }

    /// Run application migrations in the same transaction as the first edit
    /// that can see a repaired project.
    pub fn before_write(mut self, prepare: PrepareWrite) -> Self {
        self.prepare_write = Some(prepare);
        self
    }
}

impl Persistence for SqliteAdapter<'_> {
    type Transaction<'a>
        = SqliteTransaction<'a>
    where
        Self: 'a;

    fn begin(&mut self, mode: TransactionMode) -> Result<Self::Transaction<'_>, PersistenceError> {
        if mode == TransactionMode::Write && !self.connection.table_exists(None, "wg_plan_parts")? {
            migrate(&self.connection)?;
        }
        let behavior = match mode {
            TransactionMode::Read => TransactionBehavior::Deferred,
            TransactionMode::Write => TransactionBehavior::Immediate,
        };
        let inner = self.connection.transaction_with_behavior(behavior)?;
        if mode == TransactionMode::Write
            && let Some(prepare) = self.prepare_write
        {
            prepare(&inner).map_err(PersistenceError::new)?;
        }
        Ok(SqliteTransaction {
            inner,
            loaded: Cell::default(),
        })
    }
}

pub struct SqliteTransaction<'a> {
    inner: Transaction<'a>,
    loaded: Cell<Option<(String, usize)>>,
}

impl WorkGraphTransaction for SqliteTransaction<'_> {
    fn idempotency_receipt(
        &self,
        key: &str,
    ) -> Result<Option<IdempotencyReceipt>, PersistenceError> {
        let stored = self
            .inner
            .query_row(
                "SELECT fingerprint, result_json FROM wg_plan_receipts WHERE key=?1",
                [key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        stored
            .map(|(fingerprint, result)| {
                serde_json::from_str(&result)
                    .map(|result| IdempotencyReceipt {
                        fingerprint,
                        result,
                    })
                    .map_err(error)
            })
            .transpose()
    }

    fn record_idempotency(
        &mut self,
        key: &str,
        fingerprint: &str,
        result: &EditResult,
        created_at: i64,
    ) -> Result<(), PersistenceError> {
        let result = serde_json::to_string(result).map_err(error)?;
        self.inner
            .execute(
                "INSERT INTO wg_plan_receipts(key, fingerprint, result_json, created_ms) VALUES(?1, ?2, ?3, ?4)",
                params![key, fingerprint, result, created_at],
            )
            .map(|_| ())
            .map_err(error)
    }

    fn project(&self, project: &str) -> Result<Option<StoredProject>, PersistenceError> {
        let row = project_store::load(&self.inner, project)?;
        // A legacy projection can populate arbitrary missing task rows during
        // an edit. Only use the single-chunk path for fully materialized data.
        self.loaded.set(
            row.as_ref()
                .filter(|row| row.split)
                .filter(|row| row.value.graph.has_explicit_tasks())
                .map(|row| (project.to_owned(), row.value.graph.steps.len())),
        );
        Ok(row.map(|row| row.value))
    }

    fn save_project(
        &mut self,
        project: &str,
        value: &StoredProject,
        updated_at: i64,
    ) -> Result<(), PersistenceError> {
        project_store::save(
            &self.inner,
            project,
            value,
            updated_at,
            project_store::Write::Full,
        )
    }

    fn save_edit(
        &mut self,
        request: &EditRequest,
        value: &StoredProject,
        updated_at: i64,
    ) -> Result<(), PersistenceError> {
        let mode = match (&request.action, self.loaded.get_mut()) {
            (
                EditAction::ClaimTask { task, .. }
                | EditAction::ReleaseTask { task, .. }
                | EditAction::CompleteTask { task, .. },
                Some((project, steps)),
            ) if *project == request.project => project_store::Write::Task {
                index: value.graph.task_position(*task).map_err(error)?,
                previous_steps: *steps,
            },
            _ => project_store::Write::Full,
        };
        project_store::save(&self.inner, &request.project, value, updated_at, mode)
    }

    fn commit(self) -> Result<(), PersistenceError> {
        self.inner.commit().map_err(error)
    }
}

fn migrate(connection: &Connection) -> Result<(), PersistenceError> {
    let tx = Transaction::new_unchecked(connection, TransactionBehavior::Immediate)?;
    let has_meta = tx.table_exists(None, "meta")?;
    if has_meta {
        let version = tx
            .query_row(
                "SELECT value FROM meta WHERE key='workgraph_schema_version'",
                [],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if let Some(version) = version
            && !matches!(version.as_str(), "1" | "2" | "3" | SCHEMA_VERSION)
        {
            return Err(PersistenceError::new(format!(
                "work graph schema {version} is not supported"
            )));
        }
    }

    tx.execute_batch(include_str!("schema_v4.sql"))?;
    crate::session_index::refresh(&tx)?;
    tx.execute(
        "INSERT INTO meta(key, value) VALUES('workgraph_schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
        [SCHEMA_VERSION],
    )?;
    tx.commit().map_err(error)
}

impl From<rusqlite::Error> for PersistenceError {
    fn from(source: rusqlite::Error) -> Self {
        Self::new(source.to_string())
    }
}

pub(super) fn error(value: impl std::fmt::Display) -> PersistenceError {
    PersistenceError::new(value.to_string())
}
