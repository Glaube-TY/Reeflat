use super::*;
use engine::managed::documents::write_note;

#[test]
fn markdown_empty_writer_requires_checkpoint_asset() -> Result<()> {
    let (_dir, _proof, source) = create()?;
    source.prepare_sync_identity()?;
    let asset = id()?;
    let upload = id()?;
    let session = source.record_session("notes", &id()?, true, true, &Viewer)?;
    let name = format!("attachments/{}/{asset}.txt", &digest("asset")[..2]);
    session.execute("files.write",&encode(&json!({"fileId":asset,"requestId":upload,"expectedRevision":0,"fileExtension":"txt","path":name,"text":"asset"}))?)?;
    let member = id()?;
    let asset_batch = source.enqueue_file(&id()?, &member, &upload)?;
    let epoch = id()?;
    let (_, request, _) = write_note(&source, 128, &format!("rf-asset:{asset}"))?;
    assert!(matches!(
        source.enqueue_file(&epoch, &member, &request),
        Err(MISSING)
    ));
    {
        let stores = source.inner.lock().unwrap();
        let tx = stores.db[1].unchecked_transaction()?;
        assert!(
            !tx.prepare("SELECT 1 FROM sync_outbox WHERE request_id=?")?
                .exists([&request])?
        );
        engine::project_unit(&tx, &stores.path, &asset_batch.units[0], None)?;
        assert_eq!(checkpoint(&tx)?, 1);
        tx.commit()?;
    }
    let batch = source.enqueue_file(&epoch, &member, &request)?;
    let stores = source.inner.lock().unwrap();
    let tx = stores.db[1].unchecked_transaction()?;
    let (_, outcome) = engine::project_unit(&tx, &stores.path, &batch.units[0], None)?;
    assert_eq!(outcome["state"], "accepted");
    Ok(())
}

#[test]
fn markdown_513_signed_references_wait_for_pages_and_final_author() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let source = Arc::new(root);
    let epoch = id()?;
    let account = id()?;
    let hub = SyncHub::new(
        source.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let ms = now() * 1000;
    let welcome = open_peer(&source, &hub, &epoch, &account, ms)?;
    let lease = text(&welcome, "lease");
    let generation = text(&welcome["maintenance"], "memberGeneration");
    let writer = source.record_session("notes", &id()?, true, true, &Viewer)?;
    let mut body = String::new();
    let mut deferred = Vec::new();
    for n in 0..513 {
        let asset = id()?;
        let request = id()?;
        let content = format!("item {n}");
        let name = format!("attachments/{}/{asset}.txt", &digest(&content)[..2]);
        writer.execute("files.write",&encode(&json!({"fileId":asset,"requestId":request,"expectedRevision":0,"fileExtension":"txt","path":name,"text":content}))?)?;
        let asset_batch = source.enqueue_file(&epoch, generation, &request)?;
        let wire = encode(&asset_batch)?;
        if n == 512 {
            deferred = wire;
        } else {
            let response = hub.push(lease, &[&wire], ms)?;
            source.acknowledge(&epoch, &response[0])?;
        }
        body.push_str(&format!("rf-asset:{asset}\n"));
    }
    let (file, request, _) = write_note(&source, body.len() as u64, &body)?;
    let batch = source.enqueue_file(&epoch, generation, &request)?;
    let version = batch.units[0]
        .changes
        .iter()
        .find(|c| c.kind == "managed-file-version")
        .ok_or(BAD)?;
    let manifest = &version.fields["assetReferencePages"].value;
    assert_eq!(manifest["count"], "513");
    assert_eq!(manifest["pages"], "5");
    let wire = encode(&batch)?;
    assert!(wire.len() < 16384);
    let unseen = || -> Result<()> {
        assert!(hub.push(lease, &[&wire], ms).is_err());
        assert_eq!(
            source.entity("platform", "managed-file", &file)?["revision"],
            "0"
        );
        Ok(())
    };
    unseen()?;
    let response = hub.push(lease, &[&deferred], ms)?;
    source.acknowledge(&epoch, &response[0])?;
    let path = source
        .inner
        .lock()
        .unwrap()
        .path
        .join("files/.platform/transfers")
        .join(&version.blobs[0].sha256);
    let postponed = path.with_extension("withheld");
    fs::rename(&path, &postponed)?;
    unseen()?;
    fs::rename(&postponed, &path)?;
    let mut omitted = batch.clone();
    let unit = &mut omitted.units[0];
    for change in &mut unit.changes {
        if change.kind == "managed-file-version" {
            change.fields.remove("assetReferencePages");
            change.blobs.clear();
        }
        if change.kind == "managed-file" {
            change.fields.remove("assetReferences");
        }
    }
    for strip_version in [false, true] {
        let unit = &mut omitted.units[0];
        if strip_version {
            unit.changes.retain(|c| c.kind == "managed-file");
            let key = format!("platform:managed-file/{file}");
            unit.transaction.dependencies.retain(|d| d.key == key);
        }
        unit.transaction.id = unit.fingerprint()?;
        unit.transaction.signature = Some(
            STANDARD.encode(
                source
                    .signing_identity()?
                    .sign(unit.transaction.id.as_bytes())
                    .to_bytes(),
            ),
        );
        assert_eq!(hub.push(lease, &[&encode(&omitted)?], ms), Err(INTEGRITY));
        assert_eq!(
            source.entity("platform", "managed-file", &file)?["revision"],
            "0"
        );
    }
    let denied = || Err(Error("device_revoked"));
    assert_eq!(
        hub.push_checked(lease, &[&wire], ms, WriteApproval::direct(&denied)),
        Err(Error("device_revoked"))
    );
    assert_eq!(
        source.entity("platform", "managed-file", &file)?["revision"],
        "0"
    );
    let response = hub.push(lease, &[&wire], ms)?;
    assert_eq!(response[0]["results"][0]["state"], "accepted");
    assert_eq!(
        source.entity("platform", "managed-file", &file)?["revision"],
        "1"
    );
    eprintln!(
        "L3_HUB_FILE_PAGES {}",
        json!({"count":513,"pages":5,"delayed":true,"missing":true,"signedOmissionRejected":true,"revoked":true,"ready":true,"signedBytes":wire.len()})
    );
    Ok(())
}

struct Viewer;
impl records::Authority for Viewer {
    fn current(&self) -> bool {
        true
    }
}

#[test]
fn large_markdown_authenticated_windows_roundtrip() -> Result<()> {
    for total in [(4_u64 << 20) + 1, (64_u64 << 20) + 257] {
        authenticated_document(total)?;
    }
    Ok(())
}

fn authenticated_document(total: u64) -> Result<()> {
    let (dir, proof, root) = create()?;
    let source = Arc::new(root);
    let space = source.generation().space_id;
    let reader = Root::open(
        &dir.path().join("receiver"),
        Intent::Join {
            space: &space,
            device: &id()?,
        },
        proof,
    )?;
    let epoch = id()?;
    let account = id()?;
    let hub = SyncHub::new(
        source.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let ms = now() * 1000;
    let welcome = open_peer(&source, &hub, &epoch, &account, ms)?;
    let replica = open_peer(&reader, &hub, &epoch, &account, ms)?;
    let lease = text(&replica, "lease");
    let token = format!("Bearer {lease}");
    let authors = BTreeMap::from([(
        source.generation().device_id,
        source
            .signing_identity()?
            .verifying_key()
            .to_bytes()
            .to_vec(),
    )]);
    let prefix = "---\n\"title\": \"🌊\"\n\"updated\": 7\n---\n你好";
    let (file, request, blob) = write_note(&source, total, prefix)?;
    let batch = source.enqueue_file(
        &epoch,
        text(&welcome["maintenance"], "memberGeneration"),
        &request,
    )?;
    let wire = encode(&batch)?;
    assert!(wire.len() < 16384);
    hub.push(text(&welcome, "lease"), &[&wire], ms)?;
    let first = hub.pull(lease, Sequence(0), 32, ms)?;
    reader.receive_window(&epoch, &first, &authors)?;
    assert_eq!(reader.next_gap(&epoch)?, Some(blob.clone()));
    assert_eq!(
        reader.entity("platform", "managed-file", &file)?["revision"],
        "0"
    );
    let route = format!("/api/sync/blobs/{}", blob.sha256);
    assert_eq!(hub.serve("GET", &route, &token, &[], true, ms).status, 413);
    let over = vec![b'x'; 65537];
    assert_eq!(
        hub.serve(
            "PUT",
            &format!("/api/sync/blobs/{}", digest(&over)),
            &token,
            &over,
            true,
            ms
        )
        .status,
        413
    );
    let mut offset = 0;
    let mut windows = 0;
    let mut sha = ring::digest::Context::new(&ring::digest::SHA256);
    while offset < total {
        let query = ObjectWindow {
            epoch: epoch.clone(),
            blob: blob.clone(),
            offset: Some(Sequence(offset as i64)),
            download: true,
        };
        let packet = hub.serve(
            "POST",
            "/api/sync/object-window",
            &token,
            &query.encode(&[])?,
            true,
            ms,
        );
        assert_eq!(packet.status, 200);
        assert_eq!(packet.body.len(), part_size(total, offset)?);
        sha.update(&packet.body);
        offset = reader.receive_part(&epoch, &blob, Some((offset, &packet.body)))?;
        windows += 1;
        if windows == 3 {
            assert_eq!(reader.receive_part(&epoch, &blob, None)?, offset);
        }
    }
    assert_eq!(attachments::hex_digest(sha), blob.sha256);
    let tail = hub.pull(lease, Sequence(1), 32, ms)?;
    reader.receive_window(&epoch, &tail, &BTreeMap::new())?;
    assert!(reader.next_gap(&epoch)?.is_none());
    let projected = reader.entity("platform", "managed-file", &file)?;
    assert_eq!(projected["fields"]["body"]["value"], json!(blob));
    assert_eq!(
        projected["fields"]["metadataRevision"]["value"],
        digest("\"title\": \"🌊\"")
    );
    let viewer = reader.record_session("notes", &id()?, true, true, &Viewer)?;
    let read = viewer.execute(
        "files.read.chunk",
        &encode(&json!({"fileId":file,"offset":total-17,"revision":1,"encoding":"utf8"}))?,
    )?;
    assert_eq!(read["text"], "x".repeat(17));
    assert_eq!(read["contentHash"], blob.sha256);
    eprintln!(
        "L3_HUB_DOCUMENT {}",
        json!({"bytes":total,"windows":windows,"sha256":blob.sha256,"signedBytes":wire.len(),"windowFormat":STREAM_FORMAT,"resume":true,"wrongRoute":413})
    );
    Ok(())
}
