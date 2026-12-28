CREATE TABLE sparse_projection(field TEXT PRIMARY KEY,revision INTEGER NOT NULL) STRICT;
CREATE TABLE sparse_terms(field TEXT NOT NULL,kind TEXT NOT NULL,term TEXT NOT NULL,business_time TEXT NOT NULL,created_at INTEGER NOT NULL,entity_id TEXT NOT NULL,PRIMARY KEY(field,kind,term,business_time,created_at,entity_id)) STRICT;
CREATE TABLE "domain_search_entities" ("row_id" INTEGER PRIMARY KEY, "owner_domain_key" TEXT NOT NULL, "owner_entity_type_key" TEXT NOT NULL, "root_entity_id" TEXT NOT NULL, "entity_kind" TEXT NOT NULL CHECK (entity_kind IN ('root', 'block')), "entity_id" TEXT NOT NULL, "block_id" TEXT, "title" TEXT NOT NULL, "plain_text" TEXT NOT NULL, "root_updated_at" INTEGER NOT NULL, UNIQUE(owner_domain_key, entity_id), CHECK((entity_kind = 'root' AND entity_id = root_entity_id AND block_id IS NULL)OR(entity_kind = 'block' AND entity_id = block_id)));
CREATE TABLE "domain_content_tags" ("owner_domain_key" TEXT NOT NULL, "root_entity_id" TEXT NOT NULL, "block_id" TEXT NOT NULL, "tag_text" TEXT NOT NULL, "occurrence_count" INTEGER NOT NULL CHECK (occurrence_count > 0), "root_updated_at" INTEGER NOT NULL, PRIMARY KEY(owner_domain_key, root_entity_id, block_id, tag_text));
CREATE TABLE "domain_search_metadata" ("owner_domain_key" TEXT PRIMARY KEY NOT NULL, "source_state_database_id" TEXT NOT NULL, "source_shape_fingerprint" TEXT NOT NULL, "provider_identity" TEXT NOT NULL, "index_shape_identity" TEXT NOT NULL, "source_boundary" TEXT NOT NULL, "applied_dependency_vector" TEXT NOT NULL, "build_context" TEXT NOT NULL, "status" TEXT NOT NULL CHECK (status IN ('built', 'ready')), "updated_at" INTEGER NOT NULL);
CREATE INDEX domain_search_root ON domain_search_entities (owner_domain_key, root_entity_id);
CREATE INDEX domain_tags_text ON domain_content_tags (owner_domain_key, tag_text, root_entity_id);
CREATE TABLE "index_metadata" ("metadata_key" TEXT PRIMARY KEY NOT NULL, "index_schema_version" INTEGER NOT NULL CHECK (index_schema_version = 1), "source_state_database_id" TEXT NOT NULL, "source_shape_fingerprint" TEXT NOT NULL, "status" TEXT NOT NULL CHECK (status IN ('bound')), "updated_at" INTEGER NOT NULL);
CREATE TABLE managed_file_search_metadata(module_key TEXT PRIMARY KEY NOT NULL,source_proof TEXT NOT NULL,build_id TEXT NOT NULL,status TEXT NOT NULL CHECK(status IN ('building','ready')));
CREATE VIRTUAL TABLE managed_file_search_fts USING fts5(module_key UNINDEXED,file_id UNINDEXED,version_id UNINDEXED,file_created_at UNINDEXED,content,tokenize='unicode61');
CREATE TABLE store_generation (
 role TEXT PRIMARY KEY NOT NULL CHECK(role IN ('core','state','runtime','index')),
 space_id TEXT NOT NULL, device_id TEXT NOT NULL, generation TEXT NOT NULL,
 store_group_id TEXT NOT NULL, core_id TEXT NOT NULL, state_id TEXT NOT NULL,
 committed INTEGER NOT NULL CHECK(committed IN (0,1))
) STRICT;
CREATE TABLE record_index_heads(
 collection TEXT PRIMARY KEY, state_id TEXT NOT NULL, declaration_hash TEXT NOT NULL,
 source_revision INTEGER NOT NULL, version INTEGER NOT NULL, analyzer INTEGER NOT NULL,
 status TEXT NOT NULL CHECK(status IN ('building','ready')), live_count INTEGER NOT NULL, deleted_count INTEGER NOT NULL
) STRICT;
CREATE TABLE record_index_rows(
 collection TEXT NOT NULL, field_id TEXT NOT NULL, entity_id TEXT NOT NULL,
 revision INTEGER NOT NULL, deleted INTEGER NOT NULL, number_key INTEGER, text_key TEXT,
 PRIMARY KEY(collection,field_id,entity_id), CHECK(number_key IS NULL OR text_key IS NULL)
) STRICT, WITHOUT ROWID;
CREATE INDEX record_number_order ON record_index_rows(collection,field_id,deleted,number_key,entity_id) WHERE number_key IS NOT NULL;
CREATE INDEX record_text_order ON record_index_rows(collection,field_id,deleted,text_key,entity_id) WHERE text_key IS NOT NULL;
CREATE INDEX record_missing_order ON record_index_rows(collection,field_id,deleted,entity_id) WHERE number_key IS NULL AND text_key IS NULL;
CREATE VIRTUAL TABLE record_search_fts USING fts5(collection UNINDEXED,field_id UNINDEXED,entity_id UNINDEXED,revision UNINDEXED,tokens,tokenize='unicode61');
