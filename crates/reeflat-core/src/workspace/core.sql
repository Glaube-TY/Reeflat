CREATE TABLE "core_metadata" ("metadata_key" TEXT NOT NULL, "database_id" TEXT NOT NULL, "created_at" INTEGER NOT NULL, PRIMARY KEY ("metadata_key"));
CREATE TABLE "devices" ("device_id" TEXT NOT NULL, "fingerprint_hash" TEXT NOT NULL, "display_name" TEXT NOT NULL, "platform" TEXT NOT NULL, "capabilities_json" TEXT NOT NULL DEFAULT '{}', "created_at" INTEGER NOT NULL, "last_seen_at" INTEGER NOT NULL, "revoked_at" INTEGER NULL, "public_key" TEXT NULL, PRIMARY KEY ("device_id"));
CREATE TABLE "device_workspace_layouts" ("device_id" TEXT NOT NULL, "workspace_id" TEXT NOT NULL, "panel_id" TEXT NOT NULL, "x" REAL NOT NULL, "y" REAL NOT NULL, "width" REAL NOT NULL, "height" REAL NOT NULL, "z_index" INTEGER NOT NULL, "locked" INTEGER NOT NULL DEFAULT 0 CHECK ("locked" IN (0, 1)), "view_config_json" TEXT NOT NULL DEFAULT '{}', "updated_at" INTEGER NOT NULL, PRIMARY KEY ("device_id", "workspace_id", "panel_id"), FOREIGN KEY (device_id) REFERENCES devices (device_id));
CREATE TABLE "device_panel_bindings" ("device_id" TEXT NOT NULL, "panel_id" TEXT NOT NULL, "binding_key" TEXT NOT NULL, "binding_kind" TEXT NOT NULL, "value_json" TEXT NOT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("device_id", "panel_id", "binding_key"), FOREIGN KEY (device_id) REFERENCES devices (device_id));
CREATE TABLE "app_settings" ("scope" TEXT NOT NULL, "setting_key" TEXT NOT NULL, "value_json" TEXT NOT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("scope", "setting_key"));
CREATE TABLE "database_catalog_entries" ("database_key" TEXT NOT NULL, "relative_path" TEXT NOT NULL, "domain_key" TEXT NOT NULL, "criticality" TEXT NOT NULL, "schema_version" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "last_opened_at" INTEGER NOT NULL, "last_quick_check_at" INTEGER NULL, "last_full_integrity_check_at" INTEGER NULL, "last_backup_at" INTEGER NULL, PRIMARY KEY ("database_key"));
CREATE TABLE "resource_library_bindings" ("library_id" TEXT NOT NULL, "device_id" TEXT NOT NULL, "binding_kind" TEXT NOT NULL, "root_location" TEXT NOT NULL, "display_name" TEXT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("library_id", "device_id"));
CREATE TABLE "external_resource_bindings" ("resource_id" TEXT NOT NULL, "device_id" TEXT NOT NULL, "binding_kind" TEXT NOT NULL, "location" TEXT NOT NULL, "display_name" TEXT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("resource_id", "device_id"));
CREATE INDEX resource_library_bindings_device ON resource_library_bindings (device_id);
CREATE INDEX external_resource_bindings_device ON external_resource_bindings (device_id);
CREATE TRIGGER sync_space_key_immutable_update BEFORE UPDATE ON app_settings WHEN OLD.scope LIKE 'sync-space-key:%' BEGIN SELECT RAISE(ABORT,'Immutable sync space key'); END;
CREATE TRIGGER sync_space_key_immutable_delete BEFORE DELETE ON app_settings WHEN OLD.scope LIKE 'sync-space-key:%' BEGIN SELECT RAISE(ABORT,'Immutable sync space key'); END;
CREATE TRIGGER sync_control_anchor_immutable_update BEFORE UPDATE ON app_settings WHEN OLD.scope LIKE 'sync-control-anchor:%' BEGIN SELECT RAISE(ABORT,'Immutable sync control anchor'); END;
CREATE TRIGGER sync_control_anchor_immutable_delete BEFORE DELETE ON app_settings WHEN OLD.scope LIKE 'sync-control-anchor:%' BEGIN SELECT RAISE(ABORT,'Immutable sync control anchor'); END;
CREATE TRIGGER sync_pairing_intent_immutable_update BEFORE UPDATE ON app_settings WHEN OLD.scope LIKE 'sync-pairing:%' BEGIN SELECT RAISE(ABORT,'Immutable sync pairing intent'); END;
CREATE TRIGGER sync_pairing_intent_immutable_delete BEFORE DELETE ON app_settings WHEN OLD.scope LIKE 'sync-pairing:%' BEGIN SELECT RAISE(ABORT,'Immutable sync pairing intent'); END;
CREATE TABLE local_device_identity (singleton_key TEXT PRIMARY KEY CHECK(singleton_key='local'),data_space_id TEXT NOT NULL,device_id TEXT NOT NULL,created_at INTEGER NOT NULL,signing_public_key BLOB,signing_protector TEXT,signing_secret BLOB);
CREATE TRIGGER local_device_identity_fixed BEFORE UPDATE ON local_device_identity WHEN old.singleton_key<>new.singleton_key OR old.data_space_id<>new.data_space_id OR old.device_id<>new.device_id OR old.created_at<>new.created_at OR old.signing_public_key IS NOT NULL BEGIN SELECT RAISE(ABORT,'immutable_identity'); END;
CREATE TRIGGER local_device_identity_no_delete BEFORE DELETE ON local_device_identity BEGIN SELECT RAISE(ABORT,'immutable_identity'); END;
CREATE TABLE store_generation (
 role TEXT PRIMARY KEY NOT NULL CHECK(role IN ('core','state','runtime','index')),
 space_id TEXT NOT NULL, device_id TEXT NOT NULL, generation TEXT NOT NULL,
 store_group_id TEXT NOT NULL, core_id TEXT NOT NULL, state_id TEXT NOT NULL,
 committed INTEGER NOT NULL CHECK(committed IN (0,1))
) STRICT;
