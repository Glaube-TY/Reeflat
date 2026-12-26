use super::*;

pub(super) fn begin(
    db: &Connection,
    device: &str,
    request: &str,
    owner: &str,
    command: &Value,
) -> Result<()> {
    require(!db.is_autocommit(), BAD)?;
    db.execute(
        "INSERT INTO local_commits(device_id,request_id,owner_domain_key,command_json,finished) VALUES(?,?,?,?,0)",
        params![device, request, owner, canonical(command)?],
    )?;
    Ok(())
}

pub(super) fn finish(db: &Connection) -> Result<()> {
    require(!db.is_autocommit(), BAD)?;
    require(
        db.execute("UPDATE local_commits SET finished=1 WHERE finished=0", [])? == 1,
        BAD,
    )
}

pub(super) fn append(
    db: &Connection,
    kind: &str,
    entity: &str,
    before: Option<&Value>,
    result: &Value,
) -> Result<()> {
    require(!db.is_autocommit(), BAD)?;
    require(db.execute("INSERT INTO local_commit_edits(commit_seq,entity_kind,entity_id,prior_json,result_json) SELECT commit_seq,?,?,?,? FROM local_commits WHERE finished=0", params![kind,entity,before.map(canonical).transpose()?,canonical(result)?])? == 1,BAD)
}

pub(super) fn latest(db: &Connection) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(commit_seq),0) FROM local_commits WHERE finished=1",
        [],
        |row| row.get(0),
    )?)
}
