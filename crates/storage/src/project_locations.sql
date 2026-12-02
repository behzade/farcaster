CREATE TABLE IF NOT EXISTS project_identities (
    uid BLOB PRIMARY KEY CHECK(length(uid) = 16),
    name TEXT NOT NULL,
    new_directory INTEGER NOT NULL DEFAULT 0 CHECK(new_directory IN (0,1)),
    mode_revision INTEGER NOT NULL DEFAULT 0,
    default_path TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS project_roots (
    path TEXT PRIMARY KEY,
    project_uid BLOB NOT NULL REFERENCES project_identities(uid)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS project_locations (
    location_id INTEGER PRIMARY KEY REFERENCES projects(id),
    root_path TEXT NOT NULL REFERENCES project_roots(path)
);
CREATE INDEX IF NOT EXISTS project_locations_root ON project_locations(root_path);
CREATE TABLE IF NOT EXISTS managed_worktrees (
    draft_key TEXT PRIMARY KEY,
    owner_database TEXT NOT NULL,
    path TEXT NOT NULL UNIQUE,
    source TEXT NOT NULL,
    base TEXT NOT NULL,
    branch TEXT NOT NULL,
    removed INTEGER NOT NULL DEFAULT 0
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS project_identity_aliases (
    previous_uid BLOB PRIMARY KEY CHECK(length(previous_uid) = 16),
    project_uid BLOB NOT NULL REFERENCES project_identities(uid)
) WITHOUT ROWID;
