use super::*;

const PREPARE: &str = "
CREATE TEMP VIEW agent_source AS
 SELECT scope,setting_key,
        substr(setting_key,1,instr(setting_key,':')-1) AS kind,
        json_extract(value_json,'$.value.id') AS id,
        COALESCE(json_extract(value_json,'$.value.revision'),0) AS revision,
        COALESCE(json_extract(value_json,'$.value.groupId'),'') AS gid,
        COALESCE(json_extract(value_json,'$.value.sessionId'),'') AS sid,
        COALESCE(json_extract(value_json,'$.value.runId'),'') AS rid,
        COALESCE(json_extract(value_json,'$.value.archived'),0) AS archive,
        COALESCE(json_extract(value_json,'$.value.external'),0) AS external,
        COALESCE(json_extract(value_json,'$.value.updatedAt'),'') AS modified,
        COALESCE(json_extract(value_json,'$.value.expiresAt'),0) AS expires,
        CASE WHEN setting_key GLOB 'group:*' THEN '0'||substr(setting_key,7)||'0'
             WHEN json_extract(value_json,'$.value.archived')=1 OR json_extract(value_json,'$.value.groupId') IS NULL THEN '1'
             ELSE '0'||json_extract(value_json,'$.value.groupId')||'1' END
        ||CASE WHEN json_extract(value_json,'$.value.pinned')=1 THEN '0' ELSE '1' END
        ||printf('%012d',999999999999-COALESCE(unixepoch(json_extract(value_json,'$.value.updatedAt')),0)) AS rank,
        COALESCE(json_extract(value_json,'$.value.status') IN ('pending','working','unknown'),0) AS active,
        CASE WHEN json_extract(value_json,'$.value.status')='pending' THEN json_extract(value_json,'$.value.expiresAt') END AS deadline
 FROM main.app_settings
 WHERE scope GLOB 'agent:*' AND (setting_key GLOB 'session:*' OR setting_key GLOB 'group:*' OR setting_key GLOB 'confirmation:*');
CREATE TEMP TABLE agent_shelf AS SELECT * FROM agent_source;
CREATE UNIQUE INDEX temp.agent_row ON agent_shelf(scope,setting_key);
CREATE INDEX temp.agent_order ON agent_shelf(scope,external,archive,rank,id);
CREATE INDEX temp.agent_members ON agent_shelf(scope,gid,archive,id);
CREATE INDEX temp.agent_pending ON agent_shelf(scope,active,setting_key);
CREATE INDEX temp.agent_decisions ON agent_shelf(scope,sid,active,setting_key);
CREATE INDEX temp.agent_receipts ON agent_shelf(scope,sid,rid,setting_key);
CREATE INDEX temp.agent_deadline ON agent_shelf(scope,deadline) WHERE deadline IS NOT NULL;
CREATE INDEX temp.agent_archive ON agent_shelf(scope,kind,archive,external);
CREATE INDEX temp.agent_latest ON agent_shelf(scope,kind,external,archive,rank,id);
CREATE INDEX temp.agent_recent ON agent_shelf(scope,kind,external,archive,modified,id);
CREATE TEMP TABLE agent_loaded(scope TEXT,sid TEXT,PRIMARY KEY(scope,sid));
CREATE TEMP TABLE agent_position(scope TEXT,setting_key TEXT,sid TEXT,mid TEXT,role TEXT,PRIMARY KEY(scope,setting_key));
CREATE INDEX temp.agent_message ON agent_position(scope,sid,mid);
CREATE INDEX temp.agent_prompt ON agent_position(scope,sid,role,setting_key);
CREATE TEMP TABLE agent_epoch(scope TEXT PRIMARY KEY,revision TEXT);
CREATE TEMP TABLE agent_dirty(scope TEXT,setting_key TEXT,PRIMARY KEY(scope,setting_key));
CREATE TEMP TABLE agent_text(scope TEXT,setting_key TEXT,sid TEXT);
CREATE INDEX temp.agent_segment ON agent_text(scope,setting_key);
CREATE TEMP TRIGGER agent_remove AFTER DELETE ON main.app_settings WHEN old.scope GLOB 'agent:*' BEGIN
 DELETE FROM agent_shelf WHERE scope=old.scope AND setting_key=old.setting_key;
 DELETE FROM agent_position WHERE scope=old.scope AND setting_key=old.setting_key;
 DELETE FROM agent_epoch WHERE scope=old.scope AND (old.setting_key GLOB 'session:*' OR old.setting_key GLOB 'group:*' OR old.setting_key GLOB 'message:*');
 INSERT OR IGNORE INTO agent_dirty SELECT old.scope,old.setting_key WHERE old.setting_key GLOB 'message:*' OR old.setting_key GLOB 'session:*';
END;";

impl Store<'_> {
    pub(super) fn shelf(&self) -> Result<()> {
        if self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_temp_master WHERE name='agent_shelf')",
            [],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(());
        }
        let mut sql = String::from(PREPARE);
        for event in ["INSERT", "UPDATE"] {
            sql.push_str(&format!(
                "CREATE TEMP TRIGGER agent_{event} AFTER {event} ON main.app_settings WHEN new.scope GLOB 'agent:*' BEGIN
                 INSERT OR REPLACE INTO agent_shelf SELECT * FROM agent_source WHERE scope=new.scope AND setting_key=new.setting_key;
                 INSERT OR REPLACE INTO agent_position SELECT new.scope,new.setting_key,substr(new.setting_key,9,36),json_extract(new.value_json,'$.value.id'),json_extract(new.value_json,'$.value.role') WHERE new.setting_key GLOB 'message:*';
                 DELETE FROM agent_epoch WHERE scope=new.scope AND (new.setting_key GLOB 'session:*' OR new.setting_key GLOB 'group:*' OR new.setting_key GLOB 'message:*');
                 INSERT OR REPLACE INTO agent_dirty SELECT new.scope,new.setting_key WHERE new.setting_key GLOB 'message:*' OR new.setting_key GLOB 'session:*';
                 END;"
            ));
        }
        self.db.execute_batch(&sql)?;
        Ok(())
    }
}
