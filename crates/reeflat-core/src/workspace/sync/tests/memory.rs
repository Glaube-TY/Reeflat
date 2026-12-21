use super::*;

fn invoke(host: &catalog::Host, operation: &str, input: Value) -> Result<Value> {
    let value = serde_json::value::to_raw_value(&input)?;
    let result = host.api().invoke(
        &Default::default(),
        &format!("platform.agent.{operation}"),
        Some(&value),
    );
    if let Some(failure) = result.error {
        assert_eq!(failure.code(), "conflict");
        return Err(CONFLICT);
    }
    Ok(serde_json::from_str(result.value.ok_or(BAD)?.get())?)
}

#[test]
fn memory_private_shared_conflict_and_withdrawal() -> Result<()> {
    let (parent, proof, root) = create()?;
    let a = Arc::new(root);
    let space = a.generation().space_id;
    let join = |folder: &str| -> Result<Arc<Root>> {
        Ok(Arc::new(Root::open(
            &parent.path().join(folder),
            Intent::Join {
                space: &space,
                device: &id()?,
            },
            proof.clone(),
        )?))
    };
    let b = join("second")?;
    let c = join("third")?;
    let owner = shared(a.clone(), &parent.path().join("owner"))?;
    let peer = shared(b.clone(), &parent.path().join("peer"))?;
    let observer = shared(c.clone(), &parent.path().join("observer"))?;
    let epoch = id()?;
    let account = id()?;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let lease = |r: &Root| -> Result<Value> {
        let ms = now() * 1000;
        hub.handshake(
            &r.signed_probe(
                &hub.server_key(),
                Some(&epoch),
                &ticket(r, &account, ms)?,
                Some(json!({"platform":1,"content":1})),
            )?,
            false,
            true,
            ms,
        )
    };
    let mut authors = BTreeMap::new();
    for root in [&a, &b, &c] {
        lease(root)?;
        authors.insert(
            root.generation().device_id,
            root.signing_identity()?.verifying_key().to_bytes().to_vec(),
        );
    }
    let list = |h: &catalog::Host| invoke(h, "memory.list", json!({}));
    let local = invoke(
        &owner,
        "memory.save",
        json!({"text":"personal","enabled":true}),
    )?;
    let session = invoke(&owner, "sessions.create", json!({}))?;
    invoke(
        &owner,
        "groups.create",
        json!({"name":"classified","session":{"id":session["id"],"revision":0}}),
    )?;
    invoke(
        &owner,
        "draft.save",
        json!({"sessionId":session["id"],"revision":0,"text":"private","references":[]}),
    )?;
    invoke(
        &owner,
        "draft.attach",
        json!({"sessionId":session["id"],"revision":1,"attachment":{"id":id()?,"name":"local.txt","mime":"text/plain","size":1},"offset":0,"contentBase64":"YQ=="}),
    )?;
    let count = || -> Result<i64> {
        Ok(a.inner.lock().unwrap().db[1].query_row("SELECT count(*) FROM managed_files WHERE module_key='platform' AND logical_path LIKE 'settings/agent-memory/%'",[],|r|r.get(0))?)
    };
    assert_eq!(count()?, 0);
    let first = invoke(
        &owner,
        "memory.save",
        json!({"shared":true,"text":"common","enabled":true}),
    )?;
    assert_eq!(count()?, 1);
    let key = text(&first, "id");
    let enqueue = |r: &Root| -> Result<Batch> {
        let request:String=r.inner.lock().unwrap().db[1].query_row("SELECT request_id FROM managed_file_versions WHERE file_id=? ORDER BY revision DESC LIMIT 1",[key],|row|row.get(0))?;
        let batch = r.enqueue_file(
            &epoch,
            text(&lease(r)?["maintenance"], "memberGeneration"),
            &request,
        )?;
        assert_eq!(batch.units.len(), 1);
        assert_eq!(batch.units[0].changes.len(), 3);
        assert!(
            !String::from_utf8(encode(&batch)?)
                .unwrap()
                .contains(text(&session, "id"))
        );
        Ok(batch)
    };
    let push = |r: &Root, batch: &Batch, status: &str| -> Result<()> {
        for blob in batch.units[0].changes.iter().flat_map(|c| &c.blobs) {
            for other in [&a, &b, &c] {
                if other.sync_object(blob).is_err() {
                    other.store_sync_object(blob, r.sync_object(blob)?)?;
                }
            }
        }
        let result = hub.push(text(&lease(r)?, "lease"), &[&encode(batch)?], now() * 1000)?;
        assert_eq!(result[0]["results"][0]["state"], status);
        r.acknowledge(&epoch, &result[0])?;
        Ok(())
    };
    let pull = |r: &Root, after: i64| -> Result<()> {
        let page = hub.pull(text(&lease(r)?, "lease"), Sequence(after), 32, now() * 1000)?;
        r.apply_page(&epoch, &page, &authors)?;
        Ok(())
    };
    push(&a, &enqueue(&a)?, "accepted")?;
    pull(&b, 0)?;
    pull(&c, 0)?;
    assert_eq!(list(&peer)?, json!([first]));
    for op in ["sessions.list", "groups.list"] {
        assert_eq!(invoke(&peer, op, json!({}))?, json!([]));
    }
    assert_eq!(list(&owner)?.as_array().unwrap().len(), 2);
    let update = |h: &catalog::Host, body: &str| {
        invoke(
            h,
            "memory.save",
            json!({"id":key,"revision":1,"sharedState":first["sharedState"],"text":body,"enabled":true,"shared":true}),
        )
    };
    update(&owner, "left")?;
    let right = update(&peer, "right")?;
    let left_batch = enqueue(&a)?;
    let right_batch = enqueue(&b)?;
    push(&a, &left_batch, "accepted")?;
    push(&b, &right_batch, "conflict")?;
    assert_eq!(list(&owner), Err(CONFLICT));
    let conflicts = a.file_conflicts(&Value::Null)?;
    let item = &conflicts["items"][0];
    assert_eq!(item["fileId"], key);
    let choice = json!({"fileId":key,"conflictFingerprint":item["fingerprint"],"transactionId":right_batch.request_id});
    let decision = a.queue_choice(
        &epoch,
        text(&lease(&a)?["maintenance"], "memberGeneration"),
        &id()?,
        choice,
    )?;
    push(&a, &decision, "accepted")?;
    pull(&c, 1)?;
    assert_eq!(c.file_conflicts(&Value::Null)?["unresolved"], 0);
    let merged = list(&observer)?[0].clone();
    assert_eq!(merged["text"], right["text"]);
    assert!(list(&owner)?.as_array().unwrap().contains(&merged));
    assert_eq!(update(&owner, "stale"), Err(CONFLICT));
    invoke(
        &owner,
        "memory.delete",
        json!({"id":key,"revision":merged["revision"],"sharedState":merged["sharedState"]}),
    )?;
    push(&a, &enqueue(&a)?, "accepted")?;
    pull(&c, 4)?;
    assert_eq!(list(&observer)?, json!([]));
    assert_eq!(list(&owner)?, json!([local]));
    assert_eq!(count()?, 1);
    for root in [&a, &c] {
        let stores = root.inner.lock().unwrap();
        assert!(stores.db[1].prepare("SELECT 1 FROM managed_files f JOIN managed_file_versions v ON f.file_id=v.file_id AND f.revision=v.revision WHERE f.file_id=? AND f.deleted_at IS NOT NULL AND v.content_deleted=1")?.exists([key])?);
    }
    for host in [&owner, &peer, &observer] {
        host.close()
    }
    Ok(())
}
