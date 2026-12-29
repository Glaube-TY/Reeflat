CREATE TABLE sparse_import(singleton INTEGER PRIMARY KEY CHECK(singleton=1),target TEXT NOT NULL,base TEXT NOT NULL,cut TEXT NOT NULL,endpoint TEXT NOT NULL,phase TEXT NOT NULL) STRICT;
CREATE TABLE sparse_uploads(request TEXT PRIMARY KEY,subject TEXT NOT NULL,dataset TEXT NOT NULL,attachment TEXT NOT NULL,version_id TEXT NOT NULL,object_id TEXT NOT NULL,sha256 TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes>=0),received INTEGER NOT NULL CHECK(received BETWEEN 0 AND bytes),prefix_hash TEXT NOT NULL,stage TEXT NOT NULL UNIQUE,lease INTEGER NOT NULL) STRICT;
CREATE TABLE "runtime_metadata" ("metadata_key" TEXT NOT NULL, "runtime_schema_version" INTEGER NOT NULL, "source_state_database_id" TEXT NOT NULL, "applied_knowledge_revision" INTEGER NOT NULL, "status" TEXT NOT NULL, "last_rebuild_at" INTEGER NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("metadata_key"));
CREATE TABLE "scheduled_jobs" ("scheduled_job_id" TEXT NOT NULL, "source_kind" TEXT NOT NULL, "source_id" TEXT NOT NULL, "device_id" TEXT NOT NULL, "next_fire_at" INTEGER NOT NULL, "platform_notification_id" TEXT NULL, "last_delivered_at" INTEGER NULL, "last_result" TEXT NULL, "updated_at" INTEGER NOT NULL, "resolved_task_id" TEXT NULL, "intent_generation" INTEGER NULL, PRIMARY KEY ("scheduled_job_id"), UNIQUE (source_kind, source_id, device_id), CHECK ((source_kind = 'task-series-reminder' AND resolved_task_id IS NOT NULL AND intent_generation IS NOT NULL AND intent_generation >= 0) OR (source_kind IN ('knowledge-reminder', 'task-reminder') AND resolved_task_id IS NULL AND intent_generation IS NULL)), CHECK (source_kind IN ('knowledge-reminder', 'task-reminder', 'task-series-reminder')));
CREATE TABLE "reminder_projection_states" ("source_kind" TEXT NOT NULL, "device_id" TEXT NOT NULL, "source_state_database_id" TEXT NOT NULL, "status" TEXT NOT NULL, "last_reconcile_at" INTEGER NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("source_kind", "device_id"), CHECK (source_kind IN ('knowledge-reminder', 'task-reminder', 'task-series-reminder')), CHECK (status IN ('ready', 'stale', 'failed')));
CREATE TABLE "editor_recovery_drafts" ("draft_id" TEXT NOT NULL, "document_id" TEXT NOT NULL, "session_id" TEXT NOT NULL, "payload_json" TEXT NOT NULL, "payload_bytes" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("draft_id"), CHECK (payload_bytes >= 0 AND payload_bytes <= 41943040));
CREATE TABLE notification_jobs (
 job_id TEXT PRIMARY KEY NOT NULL,
 installation_id TEXT NOT NULL,
 module_key TEXT NOT NULL,
 source_key TEXT NOT NULL,
 notification_id TEXT NOT NULL,
 occurrence_key TEXT NOT NULL,
 fire_at INTEGER NOT NULL CHECK(fire_at BETWEEN 0 AND 253402300799999),
 schedule_state TEXT NOT NULL CHECK(schedule_state IN ('planned','cancelled')),
 schedule_generation INTEGER NOT NULL CHECK(schedule_generation BETWEEN 1 AND 9007199254740991),
 payload_json TEXT NOT NULL,
 payload_hash TEXT NOT NULL,
 target_json TEXT,
 delivery_state TEXT NOT NULL CHECK(delivery_state IN ('none','dispatching','accepted','unknown','missed','unavailable','permission-denied','failed')),
 delivered_at INTEGER,
 read_at INTEGER,
 cleared_at INTEGER,
 updated_at INTEGER NOT NULL,
 CHECK((delivery_state='none')=(delivered_at IS NULL))
);
CREATE INDEX idx_notification_jobs_fire_at ON notification_jobs(fire_at, job_id);
CREATE INDEX idx_notification_jobs_source ON notification_jobs(module_key, schedule_state, fire_at, job_id);
CREATE TABLE plugin_file_write_intents (
  request_id TEXT NOT NULL PRIMARY KEY,
  installation_id TEXT NOT NULL,
  module_key TEXT NOT NULL,
  file_id TEXT NOT NULL,
  version_id TEXT NOT NULL UNIQUE,
  object_id TEXT NOT NULL,
  expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
  content_hash TEXT NOT NULL,
  byte_count INTEGER NOT NULL CHECK (byte_count >= 0 AND byte_count <= 41943040),
  file_extension TEXT NOT NULL,
  logical_path TEXT NOT NULL DEFAULT '',
  mime TEXT,
  content_deleted INTEGER NOT NULL CHECK (content_deleted IN (0, 1)),
  expected_state TEXT,
  body BLOB NOT NULL CHECK (length(body) = byte_count),
  created_at INTEGER NOT NULL
);
CREATE TABLE plugin_data_write_intents (
  request_id TEXT NOT NULL PRIMARY KEY,
  installation_id TEXT NOT NULL,
  module_key TEXT NOT NULL,
  body_size INTEGER NOT NULL CHECK (body_size >= 0 AND body_size <= 7168),
  body BLOB NOT NULL CHECK (length(body) = body_size),
  created_at INTEGER NOT NULL CHECK (created_at >= 0),
  outcome TEXT NOT NULL CHECK (outcome IN ('unknown','confirmed','rejected')),
  result_revision INTEGER,
  result_revisions BLOB CHECK (result_revisions IS NULL OR length(result_revisions) <= 1024),
  error_code TEXT,
  CHECK ((outcome='unknown' AND result_revision IS NULL AND result_revisions IS NULL AND error_code IS NULL)
      OR (outcome='confirmed' AND error_code IS NULL AND ((result_revision IS NOT NULL AND result_revision >= 1 AND result_revision <= 9007199254740991 AND result_revisions IS NULL) OR (result_revision IS NULL AND result_revisions IS NOT NULL)))
      OR (outcome='rejected' AND result_revision IS NULL AND result_revisions IS NULL AND error_code IS NOT NULL AND (error_code='invalid_argument' OR error_code='not_found' OR error_code='conflict' OR error_code='forbidden' OR error_code='capability_unavailable')))
);
CREATE TABLE plugin_file_uploads (
  request_id TEXT NOT NULL PRIMARY KEY,
  installation_id TEXT NOT NULL,
  module_key TEXT NOT NULL,
  file_id TEXT NOT NULL,
  version_id TEXT NOT NULL UNIQUE,
  object_id TEXT NOT NULL UNIQUE,
  expected_revision INTEGER NOT NULL CHECK (expected_revision >= 0),
  total_bytes INTEGER NOT NULL CHECK (total_bytes >= 0 AND total_bytes <= CASE WHEN module_key='notes' AND file_extension='md' THEN 4194304 ELSE 1048576 END),
  revision INTEGER NOT NULL CHECK (revision >= 0),
  received_bytes INTEGER NOT NULL CHECK (received_bytes >= 0 AND received_bytes <= total_bytes),
  content_hash TEXT NOT NULL,
  file_extension TEXT NOT NULL,
  logical_path TEXT NOT NULL DEFAULT '',
  mime TEXT,
  expected_state TEXT,
  created_at INTEGER NOT NULL
);
CREATE TABLE plugin_file_buffers (
  request_id TEXT NOT NULL REFERENCES plugin_file_uploads(request_id) ON DELETE CASCADE,
  block_index INTEGER NOT NULL CHECK (block_index BETWEEN 0 AND 63),
  body BLOB NOT NULL CHECK (typeof(body) = 'blob' AND length(body) <= 65536),
  PRIMARY KEY(request_id,block_index)
);
CREATE TABLE plugin_file_projections (
  installation_id TEXT NOT NULL,
  module_key TEXT NOT NULL,
  file_id TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK (revision >= 1),
  phase TEXT NOT NULL CHECK (phase IN ('preparing','published','ready')),
  descriptor TEXT NOT NULL,
  descriptor_hash TEXT NOT NULL,
  byte_count INTEGER NOT NULL CHECK (byte_count >= 1 AND byte_count <= 4096),
  PRIMARY KEY (module_key,file_id)
);
CREATE TABLE plugin_dialog_drafts (
  draft_id TEXT NOT NULL PRIMARY KEY,
  installation_id TEXT NOT NULL,
  module_key TEXT NOT NULL,
  workspace_id TEXT NOT NULL,
  panel_id TEXT NOT NULL,
  view_key TEXT NOT NULL,
  package_digest TEXT NOT NULL,
  revision INTEGER NOT NULL CHECK (revision >= 1),
  phase TEXT NOT NULL CHECK (phase IN ('waiting','submitting','delivered','unknown')),
  body BLOB NOT NULL,
  content_hash TEXT NOT NULL,
  byte_count INTEGER NOT NULL CHECK (byte_count >= 0 AND byte_count <= 65536 AND length(body) = byte_count),
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);
CREATE INDEX scheduled_jobs_due ON scheduled_jobs (source_kind, device_id, next_fire_at);
CREATE TABLE platform_command_intents (request_id TEXT NOT NULL PRIMARY KEY CHECK(typeof(request_id)='text' AND length(request_id)=36),device_key TEXT NOT NULL CHECK(typeof(device_key)='text' AND length(device_key) BETWEEN 1 AND 128),operation_key TEXT NOT NULL CHECK(operation_key IN ('workspace','preferences')),input_json TEXT NOT NULL CHECK(typeof(input_json)='text' AND length(CAST(input_json AS BLOB)) BETWEEN 1 AND 32768 AND json_valid(input_json)),request_fingerprint TEXT NOT NULL CHECK(typeof(request_fingerprint)='text' AND length(request_fingerprint)=64 AND request_fingerprint NOT GLOB '*[^0-9a-f]*'),created_at INTEGER NOT NULL CHECK(typeof(created_at)='integer' AND created_at BETWEEN 0 AND 253402300799));
CREATE TRIGGER platform_command_intents_immutable_update BEFORE UPDATE ON platform_command_intents BEGIN SELECT RAISE(ABORT,'immutable platform input'); END;
CREATE TABLE plugin_scoped_file_requests (
 request_id TEXT NOT NULL PRIMARY KEY,
 installation_id TEXT NOT NULL,
 module_key TEXT NOT NULL,
 path TEXT NOT NULL,
 scope TEXT NOT NULL CHECK(scope IN ('device','external')),
 expected_hash TEXT,
 total_bytes INTEGER NOT NULL CHECK(total_bytes>=0 AND total_bytes<=1048576),
 deleting INTEGER NOT NULL CHECK(deleting IN (0,1)),
 body BLOB NOT NULL CHECK(typeof(body)='blob' AND length(body)<=total_bytes),
 revision INTEGER NOT NULL CHECK(revision>=0),
 phase TEXT NOT NULL CHECK(phase IN ('uploading','prepared','committed')),
 created_at INTEGER NOT NULL
);
CREATE TABLE store_generation (
 role TEXT PRIMARY KEY NOT NULL CHECK(role IN ('core','state','runtime','index')),
 space_id TEXT NOT NULL, device_id TEXT NOT NULL, generation TEXT NOT NULL,
 store_group_id TEXT NOT NULL, core_id TEXT NOT NULL, state_id TEXT NOT NULL,
 committed INTEGER NOT NULL CHECK(committed IN (0,1))
) STRICT;
CREATE TABLE document_stages (
 request_id TEXT PRIMARY KEY,
 installation_id TEXT NOT NULL,
 module_key TEXT NOT NULL,
 file_id TEXT NOT NULL,
 object_id TEXT NOT NULL UNIQUE,
 reserved INTEGER NOT NULL CHECK(reserved>=0),
 state TEXT NOT NULL,
 state_hash TEXT NOT NULL,
 created_at INTEGER NOT NULL
) STRICT;
CREATE TABLE document_seals (
 object_id TEXT PRIMARY KEY,
 version_id TEXT NOT NULL,
 size INTEGER NOT NULL CHECK(size>=0),
 content_hash TEXT NOT NULL,
 signing_key BLOB NOT NULL,
 revisions TEXT NOT NULL
) STRICT;
