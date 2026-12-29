CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS wg_plan_store (
  project TEXT PRIMARY KEY,
  data_json TEXT NOT NULL,
  updated_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS wg_plan_receipts (
  key TEXT PRIMARY KEY,
  fingerprint TEXT NOT NULL,
  result_json TEXT NOT NULL,
  created_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS wg_plan_parts(
  project TEXT NOT NULL, kind TEXT NOT NULL, ordinal INTEGER NOT NULL,
  data_json TEXT NOT NULL, PRIMARY KEY(project, kind, ordinal)
);
CREATE TRIGGER IF NOT EXISTS wg_parts_delete AFTER DELETE ON wg_plan_store BEGIN
  DELETE FROM wg_plan_parts WHERE project=OLD.project;
END;
CREATE TRIGGER IF NOT EXISTS wg_parts_rename AFTER UPDATE OF project ON wg_plan_store
WHEN OLD.project IS NOT NEW.project BEGIN
  UPDATE wg_plan_parts SET project=NEW.project WHERE project=OLD.project;
END;
CREATE TRIGGER IF NOT EXISTS wg_parts_replace AFTER INSERT ON wg_plan_store
WHEN CASE WHEN json_valid(NEW.data_json) THEN
  json_type(NEW.data_json,'$.graph')='object' AND json_type(NEW.data_json,'$.wgV4') IS NULL END
BEGIN DELETE FROM wg_plan_parts WHERE project=NEW.project; END;
CREATE TRIGGER IF NOT EXISTS wg_parts_import AFTER UPDATE OF data_json ON wg_plan_store
WHEN CASE WHEN json_valid(NEW.data_json) THEN
  json_type(NEW.data_json,'$.graph')='object' AND json_type(NEW.data_json,'$.wgV4') IS NULL END
BEGIN DELETE FROM wg_plan_parts WHERE project=OLD.project OR project=NEW.project; END;

-- A direct import or repair can replace a task or link without a header write.
CREATE TRIGGER IF NOT EXISTS wg_track_part_insert AFTER INSERT ON wg_plan_parts
WHEN NEW.kind IN ('tasks','sessions') BEGIN
  INSERT INTO wg_dirty_projects SELECT NEW.project
  WHERE NOT EXISTS (SELECT 1 FROM wg_dirty_projects WHERE project=NEW.project);
END;
CREATE TRIGGER IF NOT EXISTS wg_track_part_update AFTER UPDATE ON wg_plan_parts
WHEN NEW.kind IN ('tasks','sessions') BEGIN
  INSERT INTO wg_dirty_projects SELECT NEW.project
  WHERE NOT EXISTS (SELECT 1 FROM wg_dirty_projects WHERE project=NEW.project);
END;
