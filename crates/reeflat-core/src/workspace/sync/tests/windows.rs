use super::*;
mod documents;

pub(super) fn open_peer(
    root: &Root,
    hub: &SyncHub,
    epoch: &str,
    account: &str,
    ms: i64,
) -> Result<Value> {
    let probe = root.signed_probe(
        &hub.server_key(),
        Some(epoch),
        &ticket(root, account, ms)?,
        Some(json!({"platform":1,"content":1})),
    )?;
    hub.handshake(&probe, false, true, ms)
}

#[test]
fn gap_projects_independent_changes_without_confirming_missing_bytes() -> Result<()> {
    let (parent, proof, root) = create()?;
    let source = Arc::new(root);
    let space = source.generation().space_id;
    let receiver = Root::open(
        &parent.path().join("reader"),
        Intent::Join {
            space: &space,
            device: &id()?,
        },
        proof.clone(),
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
    let reader = open_peer(&receiver, &hub, &epoch, &account, ms)?;
    let author = source.generation().device_id;
    let authors = BTreeMap::from([(
        author,
        source
            .signing_identity()?
            .verifying_key()
            .to_bytes()
            .to_vec(),
    )]);
    let first = id()?;
    let second = id()?;
    let bytes = vec![27; WINDOW_BYTES + 1];
    let blob = Blob {
        bytes: Sequence(bytes.len() as i64),
        sha256: digest(&bytes),
    };
    source.store_sync_object(&blob, &bytes[..])?;
    for change in [
        edit(&first, "large", vec![blob.clone()]),
        edit(&second, "separate", vec![]),
    ] {
        let batch = source.enqueue(
            &epoch,
            text(&welcome["maintenance"], "memberGeneration"),
            &id()?,
            vec![change],
        )?;
        hub.push(text(&welcome, "lease"), &[&encode(&batch)?], ms)?;
    }
    let page = hub.pull(text(&reader, "lease"), Sequence(0), 32, ms)?;
    receiver.receive_window(&epoch, &page, &authors)?;
    assert_eq!(
        receiver.entity("content", "entry", &first)?["revision"],
        "0"
    );
    assert_eq!(
        receiver.entity("content", "entry", &second)?["revision"],
        "1"
    );
    assert_eq!(receiver.watermark(&epoch)?.2, 0);
    assert_eq!(receiver.fetch_after(&epoch)?, 2);
    assert_eq!(receiver.next_gap(&epoch)?, Some(blob.clone()));
    drop(receiver);
    let receiver = Root::open(
        &parent.path().join("reader"),
        Intent::Resume { expected: &space },
        proof,
    )?;
    assert_eq!(receiver.fetch_after(&epoch)?, 2);
    receiver.store_sync_object(&blob, &bytes[..])?;
    let mut tail = hub.pull(text(&reader, "lease"), Sequence(2), 32, ms)?;
    tail["floorSeq"] = json!("2");
    receiver.receive_window(&epoch, &tail, &BTreeMap::new())?;
    assert_eq!(receiver.watermark(&epoch)?.2, 2);
    assert_eq!(
        receiver.entity("content", "entry", &first)?["revision"],
        "1"
    );
    assert_eq!(
        receiver.entity("content", "entry", &second)?["revision"],
        "1"
    );
    assert!(receiver.next_gap(&epoch)?.is_none());
    Ok(())
}

#[test]
fn independent_text_can_pass_more_than_one_page_of_waiting_objects() -> Result<()> {
    let (_parent, _proof, root) = create()?;
    let epoch = id()?;
    let account = id()?;
    let root = Arc::new(root);
    let hub = SyncHub::new(
        root.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let welcome = open_peer(&root, &hub, &epoch, &account, now() * 1000)?;
    let generation = text(&welcome["maintenance"], "memberGeneration");
    let payload = vec![13; WINDOW_BYTES + 9];
    let blob = Blob {
        sha256: digest(&payload),
        bytes: Sequence(payload.len() as i64),
    };
    root.store_sync_object(&blob, &payload[..])?;
    for _ in 0..=256 {
        root.enqueue(
            &epoch,
            generation,
            &id()?,
            vec![edit(&id()?, "bulk", vec![blob.clone()])],
        )?;
    }
    let last = id()?;
    root.enqueue(
        &epoch,
        generation,
        &last,
        vec![edit(&id()?, "independent", vec![])],
    )?;
    let (ready, reserved) = root.pending_queues(&epoch)?;
    assert_eq!(ready.len(), 1);
    assert_eq!(parse(&ready[0])?["requestId"], last);
    assert!(reserved.is_some());
    let stores = root.inner.lock().unwrap();
    assert!(
        !stores.db[1]
            .prepare("SELECT 1 FROM sync_outbox WHERE status='sent'")?
            .exists([])?
    );
    Ok(())
}

#[test]
fn old_transport_is_rejected_before_admission() -> Result<()> {
    let (_folder, _proof, root) = create()?;
    let epoch = id()?;
    let account = id()?;
    let root = Arc::new(root);
    let hub = SyncHub::new(
        root.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let ms = now() * 1000;
    let mut old = root.signed_probe(
        &hub.server_key(),
        Some(&epoch),
        &ticket(&root, &account, ms)?,
        Some(json!({"platform":1,"content":1})),
    )?;
    old["requiredFeatures"] = json!([SPARSE_FORMAT, STREAM_FORMAT, LIST_FORMAT]);
    assert_eq!(hub.handshake(&old, false, true, ms), Err(VERSION));
    old["requiredFeatures"] = json!([SPARSE_FORMAT, STREAM_FORMAT]);
    assert_eq!(hub.handshake(&old, false, true, ms), Err(VERSION));
    old["requiredFeatures"] = json!([SPARSE_FORMAT]);
    assert_eq!(hub.handshake(&old, false, true, ms), Err(VERSION));
    Ok(())
}
