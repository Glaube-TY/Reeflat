use super::*;

pub(in crate::workspace) fn checkpoint(db: &Connection) -> Result<i64> {
    let rows=db.execute("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body)
        SELECT 1,domain,type,entity_id,CAST(json_object('domain',domain,'type',type,'entityId',entity_id,
         'revision',CAST(revision AS TEXT),'deleted',json(CASE deleted WHEN 1 THEN 'true' ELSE 'false' END),
         'fields',json(CAST(fields AS TEXT)),'opaque',json(CAST(opaque AS TEXT)),
         'tombstone',json(CAST(tombstone_stamp AS TEXT)),'blobs',json(CAST(blobs AS TEXT)),
         'conflicts',json(CAST(conflicts AS TEXT))) AS BLOB)
        FROM sync_entity_clock",[])?;
    Ok(i64::from(rows != 0))
}

fn blobs(db: &Connection, row: i64, mut visit: impl FnMut(&Blob) -> Result<()>) -> Result<()> {
    let mut stmt=db.prepare_cached("SELECT value FROM hub_sync_checkpoint c, json_each(CAST(c.body AS TEXT),'$.blobs') WHERE c.rowid=? AND value IS NOT NULL")?;
    let mut cursor = stmt.query([row])?;
    while let Some(r) = cursor.next()? {
        let blob: Blob = serde_json::from_str(r.get_ref(0)?.as_str().map_err(|_| INTEGRITY)?)?;
        require(hash_valid(&blob.sha256) && blob.bytes.0 >= 0, INTEGRITY)?;
        visit(&blob)?;
    }
    Ok(())
}

pub(super) fn send_checkpoint<W: Write>(
    db: &Connection,
    output: &mut W,
    mut append: impl FnMut(&mut W, &Blob) -> Result<()>,
) -> Result<()> {
    let mut select=db.prepare("SELECT rowid,domain,type,entity_id,length(body) FROM hub_sync_checkpoint WHERE checkpoint_seq=1 ORDER BY domain,type,entity_id")?;
    let mut rows = select.query([])?;
    let mut block = vec![0; BLOCK_BYTES];
    while let Some(row) = rows.next()? {
        let key: i64 = row.get(0)?;
        let header = (
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, u64>(4)?,
        );
        frame(output, &encode(&header)?)?;
        let mut input =
            db.blob_open(rusqlite::MAIN_DB, "hub_sync_checkpoint", "body", key, true)?;
        for _ in 0..header.3.div_ceil(BLOCK_BYTES as u64) {
            let size = input.read(&mut block)?;
            require(size > 0, INTEGRITY)?;
            frame(output, &block[..size])?;
        }
        blobs(db, key, |blob| append(output, blob))?;
    }
    Ok(())
}

pub(super) fn receive_checkpoint<R: Read>(
    db: &Connection,
    input: &mut std::io::Take<R>,
    header: &[u8],
    mut include: impl FnMut(&Blob, &mut dyn Read) -> Result<()>,
) -> Result<u64> {
    let (domain, kind, entity, bytes): (String, String, String, u64) =
        serde_json::from_slice(header)?;
    require(
        bytes > 0
            && bytes <= input.limit()
            && !domain.is_empty()
            && !kind.is_empty()
            && !entity.is_empty(),
        INTEGRITY,
    )?;
    let key=db.prepare_cached("INSERT INTO hub_sync_checkpoint(checkpoint_seq,domain,type,entity_id,body) VALUES(1,?,?,?,zeroblob(?))")?.insert(params![domain,kind,entity,bytes])?;
    let mut output = db.blob_open(rusqlite::MAIN_DB, "hub_sync_checkpoint", "body", key, false)?;
    let mut offset = 0;
    while offset < bytes {
        let block = read_frame(input, BLOCK_BYTES)?;
        require(
            block.len() as u64 == (bytes - offset).min(BLOCK_BYTES as u64),
            INTEGRITY,
        )?;
        output.write_all(&block)?;
        offset += block.len() as u64;
    }
    output.close()?;
    let inserted=db.prepare_cached("INSERT INTO sync_entity_clock
         SELECT domain,type,entity_id,CAST(body->>'revision' AS INTEGER),body->>'deleted',
           CASE WHEN json_type(body,'$.tombstone')!='null' THEN CAST(body->'tombstone' AS BLOB) END,
           CAST(body->'fields' AS BLOB),CAST(body->'opaque' AS BLOB),CAST(body->'blobs' AS BLOB),CAST(body->'conflicts' AS BLOB)
         FROM (SELECT domain,type,entity_id,CAST(body AS TEXT) AS body FROM hub_sync_checkpoint WHERE rowid=?)
         WHERE domain=body->>'domain' AND type=body->>'type' AND entity_id=body->>'entityId'
           AND json_type(body,'$.deleted') IN ('true','false') AND json_type(body,'$.blobs') IN ('array','null')
           AND CAST(CAST(body->>'revision' AS INTEGER) AS TEXT)=body->>'revision'")?.execute([key])?;
    require(inserted == 1, INTEGRITY)?;
    blobs(db, key, |blob| include(blob, input))?;
    Ok(bytes)
}
