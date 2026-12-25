CREATE TABLE sparse_groups(entity TEXT NOT NULL,field TEXT NOT NULL,group_id TEXT NOT NULL,PRIMARY KEY(entity,field)) STRICT;
CREATE TABLE sparse_replica(singleton INTEGER PRIMARY KEY CHECK(singleton=1),binding TEXT NOT NULL,watermark INTEGER NOT NULL,proof TEXT NOT NULL) STRICT;
CREATE TABLE sparse_journal(id TEXT PRIMARY KEY,request TEXT NOT NULL UNIQUE,envelope TEXT NOT NULL,pending INTEGER NOT NULL CHECK(pending IN (0,1)),isolation TEXT NOT NULL) STRICT;
CREATE TABLE sparse_clock(singleton INTEGER PRIMARY KEY CHECK(singleton=1),revision INTEGER NOT NULL,catalog TEXT NOT NULL) STRICT;
INSERT INTO sparse_clock VALUES(1,0,'');
CREATE TABLE sparse_editions(id TEXT PRIMARY KEY,version INTEGER NOT NULL UNIQUE) STRICT;
CREATE TABLE sparse_ids(id TEXT PRIMARY KEY,kind TEXT NOT NULL,source TEXT NOT NULL,parent TEXT NOT NULL,created_by TEXT NOT NULL) STRICT;
CREATE TABLE sparse_catalog(id TEXT PRIMARY KEY REFERENCES sparse_ids,body TEXT NOT NULL CHECK(json_valid(body)),version INTEGER NOT NULL) STRICT;
CREATE TABLE sparse_descriptions(id TEXT NOT NULL REFERENCES sparse_ids,version INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(id,version)) STRICT;
CREATE TABLE sparse_records(entity_id TEXT PRIMARY KEY REFERENCES sparse_ids,collection TEXT NOT NULL REFERENCES sparse_catalog,deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),business_time TEXT NOT NULL,created_at INTEGER NOT NULL,revision INTEGER NOT NULL CHECK(revision>0),updated_at INTEGER,deleted_at INTEGER,payload TEXT NOT NULL CHECK(json_valid(payload))) STRICT;
CREATE INDEX sparse_timeline ON sparse_records(collection,deleted,business_time,created_at,entity_id);
CREATE INDEX sparse_collection ON sparse_records(collection,deleted,entity_id);
CREATE TABLE sparse_items(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,element TEXT NOT NULL REFERENCES sparse_ids,position INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,position),UNIQUE(element)) STRICT;
CREATE TABLE sparse_claims(field TEXT NOT NULL REFERENCES sparse_catalog,normalized TEXT NOT NULL,entity TEXT NOT NULL REFERENCES sparse_records,PRIMARY KEY(field,normalized),UNIQUE(entity,field)) STRICT;
CREATE TABLE sparse_links(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,target TEXT NOT NULL REFERENCES sparse_records,PRIMARY KEY(entity,field,target)) STRICT;
CREATE INDEX sparse_inbound ON sparse_links(target);
CREATE TABLE sparse_history(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,revision INTEGER NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,revision)) STRICT;
CREATE TABLE sparse_conflicts(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,head TEXT NOT NULL,body TEXT NOT NULL CHECK(json_valid(body)),PRIMARY KEY(entity,field,head)) STRICT;
CREATE TABLE sparse_receipts(request TEXT PRIMARY KEY,digest TEXT NOT NULL,entity TEXT NOT NULL,revision INTEGER NOT NULL) STRICT;
CREATE TABLE sparse_objects(object_id TEXT PRIMARY KEY REFERENCES sparse_ids,sha256 TEXT NOT NULL,bytes INTEGER NOT NULL CHECK(bytes BETWEEN 0 AND 67108864),layout TEXT NOT NULL) STRICT;
CREATE TABLE sparse_attachments(version_id TEXT PRIMARY KEY REFERENCES sparse_ids,attachment TEXT NOT NULL REFERENCES sparse_ids,object_id TEXT NOT NULL REFERENCES sparse_objects,predecessor TEXT REFERENCES sparse_attachments,name TEXT NOT NULL,mime TEXT NOT NULL,deleted INTEGER NOT NULL CHECK(deleted IN (0,1))) STRICT;
CREATE TABLE sparse_assets(entity TEXT NOT NULL REFERENCES sparse_records,field TEXT NOT NULL REFERENCES sparse_catalog,version_id TEXT NOT NULL REFERENCES sparse_attachments,PRIMARY KEY(entity,field,version_id)) STRICT;
CREATE TABLE "state_metadata" ("metadata_key" TEXT NOT NULL, "database_id" TEXT NOT NULL, "shared_state_schema_version" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, PRIMARY KEY ("metadata_key"), CHECK(metadata_key='state' AND shared_state_schema_version=1));
CREATE TABLE "workspaces" ("workspace_id" TEXT NOT NULL, "name" TEXT NOT NULL, "icon_key" TEXT NULL, "position" TEXT COLLATE BINARY NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, PRIMARY KEY ("workspace_id"));
CREATE TABLE "workspace_panels" ("panel_id" TEXT NOT NULL, "workspace_id" TEXT NOT NULL, "module_key" TEXT NOT NULL, "view_key" TEXT NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, PRIMARY KEY ("panel_id"), FOREIGN KEY (workspace_id) REFERENCES workspaces (workspace_id));
CREATE TABLE "file_objects" ("object_id" TEXT NOT NULL, "content_hash" TEXT NOT NULL, "relative_path" TEXT NOT NULL, "size" INTEGER NOT NULL, "mime" TEXT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, PRIMARY KEY ("object_id"));
CREATE TABLE "platform_user_preferences" ("revision" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, "preference_id" TEXT NOT NULL, "singleton_key" TEXT NOT NULL, "global_theme_key" TEXT NOT NULL, "workspace_sidebar_visible" INTEGER NOT NULL CHECK ("workspace_sidebar_visible" IN (0, 1)), "panel_headers_visible" INTEGER NOT NULL CHECK ("panel_headers_visible" IN (0, 1)), PRIMARY KEY ("preference_id"), UNIQUE(singleton_key), CHECK(singleton_key='user' AND revision>0 AND deleted_at IS NULL), CHECK(length(global_theme_key) BETWEEN 1 AND 64));
CREATE TABLE "managed_files" ("revision" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, "file_id" TEXT NOT NULL, "module_key" TEXT NOT NULL, "file_extension" TEXT NOT NULL, "logical_path" TEXT NOT NULL DEFAULT '', PRIMARY KEY ("file_id"), CHECK(revision>0));
CREATE TABLE managed_object_retirements (object_id TEXT PRIMARY KEY,module_key TEXT NOT NULL,content_hash TEXT NOT NULL,size INTEGER NOT NULL CHECK(size>=0));
CREATE TABLE "managed_file_versions" ("revision" INTEGER NOT NULL, "created_at" INTEGER NOT NULL, "updated_at" INTEGER NOT NULL, "deleted_at" INTEGER NULL, "version_id" TEXT NOT NULL, "file_id" TEXT NOT NULL, "object_id" TEXT NOT NULL, "previous_version_id" TEXT NULL, "request_id" TEXT NOT NULL, "request_digest" TEXT NOT NULL, "expected_state" TEXT NULL, "content_deleted" INTEGER NOT NULL CHECK ("content_deleted" IN (0, 1)), PRIMARY KEY ("version_id"), UNIQUE(file_id,revision), UNIQUE(request_id), CHECK(revision>0 AND deleted_at IS NULL AND updated_at=created_at), CHECK(length(request_digest)=64 AND request_digest NOT GLOB '*[^0-9a-f]*'), FOREIGN KEY(file_id) REFERENCES managed_files(file_id), FOREIGN KEY(object_id) REFERENCES file_objects(object_id));
CREATE TABLE "entity_ownerships" ("entity_id" TEXT NOT NULL, "data_class" TEXT NOT NULL, "owner_domain_key" TEXT NOT NULL, "entity_type_key" TEXT NOT NULL, "container_entity_id" TEXT NULL, "purged_at" INTEGER NULL, PRIMARY KEY ("entity_id"), CHECK(data_class IN ('platform','module')), UNIQUE(entity_id,owner_domain_key,entity_type_key), UNIQUE(entity_id,owner_domain_key), FOREIGN KEY(container_entity_id,owner_domain_key) REFERENCES entity_ownerships(entity_id,owner_domain_key));
CREATE TABLE "domain_query_states" ("domain_key" TEXT NOT NULL, "context_epoch" TEXT NOT NULL, "revision" INTEGER NOT NULL, PRIMARY KEY ("domain_key"), CHECK(revision>=0));
CREATE TABLE "shared_state_schema_identity" ("singleton_key" TEXT NOT NULL, "schema_shape_fingerprint" TEXT NOT NULL, "module_descriptions_json" TEXT NOT NULL, PRIMARY KEY ("singleton_key"), CHECK(singleton_key='shared-state'), CHECK(length(schema_shape_fingerprint)=64 AND schema_shape_fingerprint NOT GLOB '*[^0-9a-f]*'), CHECK(length(CAST(module_descriptions_json AS BLOB))<=131072), CHECK(json_valid(module_descriptions_json) AND json_type(module_descriptions_json)='object'));
CREATE UNIQUE INDEX entity_ownerships_uuid ON entity_ownerships(lower(entity_id));
CREATE TRIGGER entity_ownerships_immutable BEFORE UPDATE ON "entity_ownerships" WHEN NEW."entity_id" IS NOT OLD."entity_id" OR NEW."data_class" IS NOT OLD."data_class" OR NEW."owner_domain_key" IS NOT OLD."owner_domain_key" OR NEW."entity_type_key" IS NOT OLD."entity_type_key" OR NEW."container_entity_id" IS NOT OLD."container_entity_id" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE TRIGGER ownership_no_delete BEFORE DELETE ON entity_ownerships BEGIN SELECT RAISE(ABORT,'Ownership reservation cannot be deleted'); END;
CREATE TRIGGER platform_user_preferences_immutable BEFORE UPDATE ON "platform_user_preferences" WHEN NEW."preference_id" IS NOT OLD."preference_id" OR NEW."created_at" IS NOT OLD."created_at" OR NEW."singleton_key" IS NOT OLD."singleton_key" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE TRIGGER workspaces_immutable BEFORE UPDATE ON "workspaces" WHEN NEW."workspace_id" IS NOT OLD."workspace_id" OR NEW."created_at" IS NOT OLD."created_at" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE TRIGGER workspace_panels_immutable BEFORE UPDATE ON "workspace_panels" WHEN NEW."panel_id" IS NOT OLD."panel_id" OR NEW."created_at" IS NOT OLD."created_at" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE INDEX file_objects_content_hash ON file_objects(content_hash);
CREATE TABLE file_payloads(object_id TEXT PRIMARY KEY REFERENCES file_objects(object_id) ON DELETE CASCADE, content BLOB NOT NULL CHECK(length(content)<=65536)) STRICT;
CREATE TABLE file_catalog_revisions(module_key TEXT PRIMARY KEY, revision INTEGER NOT NULL) STRICT;
CREATE TRIGGER file_catalog_insert AFTER INSERT ON managed_files BEGIN INSERT INTO file_catalog_revisions VALUES(NEW.module_key,1) ON CONFLICT(module_key) DO UPDATE SET revision=revision+1; END;
CREATE TRIGGER file_catalog_update AFTER UPDATE ON managed_files BEGIN UPDATE file_catalog_revisions SET revision=revision+1 WHERE module_key=NEW.module_key; END;
CREATE TRIGGER file_catalog_remove AFTER DELETE ON managed_files BEGIN UPDATE file_catalog_revisions SET revision=revision+1 WHERE module_key=OLD.module_key; END;
CREATE INDEX file_catalog_path ON managed_files(module_key,lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END));
CREATE INDEX file_catalog_created ON managed_files(module_key,deleted_at,created_at,file_id);
CREATE INDEX file_catalog_updated ON managed_files(module_key,deleted_at,updated_at,file_id);
CREATE INDEX file_catalog_prefix ON managed_files(module_key,deleted_at,logical_path,file_id);
CREATE TABLE file_conflicts(file_id TEXT PRIMARY KEY) STRICT;
CREATE TRIGGER file_objects_immutable BEFORE UPDATE ON "file_objects" WHEN NEW."object_id" IS NOT OLD."object_id" OR NEW."created_at" IS NOT OLD."created_at" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE TRIGGER managed_files_immutable BEFORE UPDATE ON "managed_files" WHEN NEW."file_id" IS NOT OLD."file_id" OR NEW."created_at" IS NOT OLD."created_at" OR NEW."module_key" IS NOT OLD."module_key" OR NEW."file_extension" IS NOT OLD."file_extension" OR NEW."logical_path" IS NOT OLD."logical_path" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE TRIGGER managed_file_versions_immutable BEFORE UPDATE ON "managed_file_versions" WHEN NEW."version_id" IS NOT OLD."version_id" OR NEW."created_at" IS NOT OLD."created_at" OR NEW."file_id" IS NOT OLD."file_id" OR NEW."object_id" IS NOT OLD."object_id" OR NEW."previous_version_id" IS NOT OLD."previous_version_id" OR NEW."request_id" IS NOT OLD."request_id" OR NEW."request_digest" IS NOT OLD."request_digest" OR NEW."expected_state" IS NOT OLD."expected_state" OR NEW."revision" IS NOT OLD."revision" OR NEW."content_deleted" IS NOT OLD."content_deleted" OR NEW."updated_at" IS NOT OLD."updated_at" OR NEW."deleted_at" IS NOT OLD."deleted_at" BEGIN SELECT RAISE(ABORT,'Canonical identity/address is immutable'); END;
CREATE UNIQUE INDEX managed_files_path ON managed_files(module_key,(CASE WHEN logical_path='' THEN file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END ELSE logical_path END) COLLATE NOCASE);
CREATE TABLE local_command_receipts (device_id TEXT NOT NULL,request_id TEXT NOT NULL,owner_domain_key TEXT NOT NULL,request_fingerprint TEXT NOT NULL,result_json TEXT NOT NULL CHECK(json_valid(result_json)),created_at INTEGER NOT NULL,PRIMARY KEY(device_id,request_id));
CREATE TRIGGER local_command_receipts_immutable BEFORE UPDATE ON local_command_receipts BEGIN SELECT RAISE(ABORT,'immutable_receipt'); END;
CREATE TRIGGER local_command_receipts_no_delete BEFORE DELETE ON local_command_receipts BEGIN SELECT RAISE(ABORT,'immutable_receipt'); END;
CREATE INDEX workspace_positions ON workspaces(position,workspace_id) WHERE deleted_at IS NULL;
CREATE TABLE workspace_moves (op_id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,position TEXT NOT NULL,logical_seq INTEGER NOT NULL,writer_gen TEXT NOT NULL,left_id TEXT NOT NULL,right_id TEXT NOT NULL,list_generation TEXT NOT NULL);
CREATE INDEX workspace_move_clock ON workspace_moves(logical_seq);
CREATE INDEX workspace_move_history ON workspace_moves(workspace_id,logical_seq,writer_gen,op_id);
CREATE TABLE sync_pending (epoch TEXT NOT NULL,entity_key TEXT NOT NULL,tx_id TEXT NOT NULL,local_order INTEGER NOT NULL,visible TEXT,PRIMARY KEY(epoch,entity_key,local_order));
CREATE INDEX sync_pending_transactions ON sync_pending(tx_id);
CREATE TABLE panel_removals (workspace_id TEXT NOT NULL,panel_id TEXT NOT NULL,removed_at INTEGER NOT NULL,PRIMARY KEY(workspace_id,panel_id));
CREATE TABLE sync_outbox (local_order INTEGER PRIMARY KEY,request_id TEXT NOT NULL UNIQUE,epoch TEXT NOT NULL,body BLOB NOT NULL,body_sha256 TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('queued','sent','terminal','blocked')),server_seq INTEGER CHECK(server_seq>=0));
CREATE INDEX sync_outbox_status_order ON sync_outbox(status,local_order);
CREATE TABLE sync_entity_clock (domain TEXT NOT NULL,type TEXT NOT NULL,entity_id TEXT NOT NULL,revision INTEGER NOT NULL CHECK(revision>=0),deleted INTEGER NOT NULL CHECK(deleted IN (0,1)),tombstone_stamp BLOB,fields BLOB NOT NULL,opaque BLOB NOT NULL,blobs BLOB NOT NULL,conflicts BLOB NOT NULL,PRIMARY KEY(domain,type,entity_id));
CREATE TRIGGER catalog_conflicts_insert AFTER INSERT ON sync_entity_clock WHEN NEW.domain='platform' AND NEW.type='managed-file' AND json_array_length(CAST(NEW.conflicts AS TEXT))>0 BEGIN INSERT OR IGNORE INTO file_conflicts VALUES(NEW.entity_id); UPDATE file_catalog_revisions SET revision=revision+1 WHERE module_key=(SELECT module_key FROM managed_files WHERE file_id=NEW.entity_id); END;
CREATE TRIGGER catalog_conflicts_update AFTER UPDATE OF conflicts ON sync_entity_clock WHEN NEW.domain='platform' AND NEW.type='managed-file' AND OLD.conflicts<>NEW.conflicts BEGIN DELETE FROM file_conflicts WHERE file_id=NEW.entity_id; INSERT INTO file_conflicts SELECT NEW.entity_id WHERE json_array_length(CAST(NEW.conflicts AS TEXT))>0; UPDATE file_catalog_revisions SET revision=revision+1 WHERE module_key=(SELECT module_key FROM managed_files WHERE file_id=NEW.entity_id); END;
CREATE TRIGGER catalog_conflicts_delete AFTER DELETE ON sync_entity_clock WHEN OLD.domain='platform' AND OLD.type='managed-file' BEGIN DELETE FROM file_conflicts WHERE file_id=OLD.entity_id; END;
CREATE TABLE sync_cursor (space_id TEXT NOT NULL,epoch TEXT NOT NULL,last_applied_seq INTEGER NOT NULL DEFAULT 0 CHECK(last_applied_seq>=0),hlc_ms INTEGER NOT NULL DEFAULT 0 CHECK(hlc_ms>=0),hlc_logical INTEGER NOT NULL DEFAULT 0 CHECK(hlc_logical BETWEEN 0 AND 65535),latest_seq INTEGER NOT NULL DEFAULT 0 CHECK(latest_seq>=0),visible_seq INTEGER NOT NULL DEFAULT 0 CHECK(visible_seq BETWEEN 0 AND latest_seq),floor_seq INTEGER NOT NULL DEFAULT 0 CHECK(floor_seq BETWEEN 0 AND visible_seq),held_entries BLOB,pending_entry BLOB,last_confirmed_at INTEGER NOT NULL DEFAULT 0 CHECK(last_confirmed_at>=0),PRIMARY KEY(space_id,epoch));
CREATE TABLE hub_sync_log (server_seq INTEGER PRIMARY KEY CHECK(server_seq>0),writer_id TEXT NOT NULL,request_id TEXT NOT NULL,body BLOB NOT NULL,published INTEGER NOT NULL CHECK(published IN (0,1)),created_at INTEGER NOT NULL,UNIQUE(writer_id,request_id));
CREATE INDEX hub_sync_pending_publication ON hub_sync_log(server_seq) WHERE published=0;
CREATE TABLE hub_sync_receipts (writer_id TEXT NOT NULL,request_id TEXT NOT NULL,body_sha256 TEXT NOT NULL,result BLOB NOT NULL,server_seq INTEGER CHECK(server_seq>0),PRIMARY KEY(writer_id,request_id));
CREATE TABLE hub_sync_checkpoint (checkpoint_seq INTEGER NOT NULL CHECK(checkpoint_seq>=0),domain TEXT NOT NULL,type TEXT NOT NULL,entity_id TEXT NOT NULL,body BLOB NOT NULL,replaced_at INTEGER,PRIMARY KEY(checkpoint_seq,domain,type,entity_id));
CREATE TABLE store_generation (
 role TEXT PRIMARY KEY NOT NULL CHECK(role IN ('core','state','runtime','index')),
 space_id TEXT NOT NULL, device_id TEXT NOT NULL, generation TEXT NOT NULL,
 store_group_id TEXT NOT NULL, core_id TEXT NOT NULL, state_id TEXT NOT NULL,
 committed INTEGER NOT NULL CHECK(committed IN (0,1))
) STRICT;
CREATE TABLE record_collections (
 plugin_key TEXT NOT NULL, type_key TEXT NOT NULL, source TEXT NOT NULL, collection TEXT NOT NULL UNIQUE REFERENCES sparse_catalog(id), declaration TEXT NOT NULL CHECK(json_valid(declaration)),
 PRIMARY KEY(plugin_key,type_key)
 ) STRICT;
CREATE TABLE plugin_metadata (
 plugin_key TEXT NOT NULL, setting_key TEXT NOT NULL, value TEXT NOT NULL,
 PRIMARY KEY(plugin_key,setting_key)
 ) STRICT;
CREATE VIEW plugin_records AS SELECT r.entity_id,c.plugin_key,c.type_key,r.revision,r.created_at,r.updated_at,r.deleted_at,r.payload FROM sparse_records r JOIN record_collections c ON r.collection=c.collection;
CREATE TRIGGER record_owner_immutable BEFORE UPDATE ON sparse_records WHEN NEW.entity_id<>OLD.entity_id OR NEW.collection<>OLD.collection OR NEW.created_at<>OLD.created_at BEGIN SELECT RAISE(ABORT,'Record identity is immutable'); END;
CREATE TABLE plugin_unique_keys (
 plugin_key TEXT NOT NULL, type_key TEXT NOT NULL, entity_id TEXT NOT NULL,
 key_index INTEGER NOT NULL, key_value TEXT NOT NULL,
 PRIMARY KEY(plugin_key,type_key,key_index,key_value),
 UNIQUE(entity_id,key_index),
 FOREIGN KEY(entity_id) REFERENCES sparse_records(entity_id), FOREIGN KEY(entity_id,plugin_key,type_key) REFERENCES entity_ownerships(entity_id,owner_domain_key,entity_type_key) DEFERRABLE INITIALLY DEFERRED
 ) STRICT;
CREATE TABLE plugin_record_references (
 plugin_key TEXT NOT NULL, type_key TEXT NOT NULL, entity_id TEXT NOT NULL, field_key TEXT NOT NULL,
 target_type TEXT NOT NULL, target_id TEXT NOT NULL,
 PRIMARY KEY(entity_id,field_key),
 FOREIGN KEY(entity_id) REFERENCES sparse_records(entity_id), FOREIGN KEY(entity_id,plugin_key,type_key) REFERENCES entity_ownerships(entity_id,owner_domain_key,entity_type_key) DEFERRABLE INITIALLY DEFERRED,
 FOREIGN KEY(target_id) REFERENCES sparse_records(entity_id) DEFERRABLE INITIALLY DEFERRED, FOREIGN KEY(target_id,plugin_key,target_type) REFERENCES entity_ownerships(entity_id,owner_domain_key,entity_type_key) DEFERRABLE INITIALLY DEFERRED
 ) STRICT;
