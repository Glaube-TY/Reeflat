use super::*;

pub(super) fn invalid_version(
    mut batch: Batch,
    actor: &Root,
    field: &str,
    value: Value,
) -> Result<Vec<u8>> {
    let unit = &mut batch.units[0];
    let version = unit
        .changes
        .iter_mut()
        .find(|c| c.kind == "managed-file-version")
        .ok_or(BAD)?;
    version.fields.get_mut(field).ok_or(BAD)?.value = value;
    unit.transaction.id = unit.fingerprint()?;
    unit.transaction.signature = Some(
        STANDARD.encode(
            actor
                .signing_identity()?
                .sign(unit.transaction.id.as_bytes())
                .to_bytes(),
        ),
    );
    encode(&batch)
}

fn setting(host: &catalog::Host, write: Option<Value>) -> Result<Value> {
    let op = if write.is_some() {
        "platform.settings.shared.change"
    } else {
        "platform.settings.shared.read"
    };
    let input = serde_json::value::to_raw_value(
        &write.unwrap_or_else(|| json!({"key":"mobile-home","defaultValue":null})),
    )?;
    let reply = host.api().invoke(&Default::default(), op, Some(&input));
    assert!(reply.error.is_none(), "{op}: {:?}", reply.error);
    Ok(serde_json::from_str(reply.value.ok_or(BAD)?.get())?)
}

fn scenario(reverse: bool, equal: bool) -> Result<()> {
    let (dir, proof, root) = create()?;
    let a = Arc::new(root);
    let space = a.generation().space_id;
    let join = |name: &str| -> Result<Arc<Root>> {
        Ok(Arc::new(Root::open(
            &dir.path().join(name),
            Intent::Join {
                space: &space,
                device: &id()?,
            },
            proof.clone(),
        )?))
    };
    let b = join("b")?;
    let c = join("c")?;
    let roots = [&a, &b, &c];
    let epoch = id()?;
    let account = id()?;
    let hub = SyncHub::new(
        a.clone(),
        epoch.clone(),
        account.clone(),
        ISSUER.into(),
        keys(),
    )?;
    let session = |r: &Root| -> Result<Value> {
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
    for r in roots {
        session(r)?;
        authors.insert(
            r.generation().device_id,
            r.signing_identity()?.verifying_key().to_bytes().to_vec(),
        );
    }
    let generation = |r: &Root| -> Result<String> {
        Ok(text(&session(r)?["maintenance"], "memberGeneration").to_owned())
    };
    let send = |r: &Root, batch: &Batch, expected: &str| -> Result<()> {
        for blob in batch.units[0].changes.iter().flat_map(|c| &c.blobs) {
            for receiver in roots {
                if receiver.sync_object(blob).is_err() {
                    receiver.store_sync_object(blob, r.sync_object(blob)?)?;
                }
            }
        }
        let lease = session(r)?;
        let wire = encode(batch)?;
        let receipt = hub.push(text(&lease, "lease"), &[&wire], now() * 1000)?;
        assert_eq!(receipt[0]["results"][0]["state"], expected);
        assert_eq!(
            hub.push(text(&lease, "lease"), &[&wire], now() * 1000)?,
            receipt
        );
        r.acknowledge(&epoch, &receipt[0])?;
        Ok(())
    };
    let pull = |r: &Root| -> Result<()> {
        let after = r.watermark(&epoch)?.2;
        let page = hub.pull(
            text(&session(r)?, "lease"),
            Sequence(after),
            1,
            now() * 1000,
        )?;
        r.apply_page(&epoch, &page, &authors)?;
        assert_eq!(r.watermark(&epoch)?.2, after + 1);
        assert!(r.apply_page(&epoch, &page, &authors).is_err());
        assert_eq!(r.watermark(&epoch)?.2, after + 1);
        Ok(())
    };
    let baseline = a.mobile_baseline(&epoch)?.ok_or(BAD)?;
    send(
        &a,
        &a.enqueue_file(&epoch, &generation(&a)?, &baseline)?,
        "accepted",
    )?;
    pull(&b)?;
    pull(&c)?;
    let hosts = [
        shared(a.clone(), &dir.path().join("ha"))?,
        shared(b.clone(), &dir.path().join("hb"))?,
        shared(c.clone(), &dir.path().join("hc"))?,
    ];
    let edit = |i: usize, tab: &str| -> Result<Batch> {
        let current = setting(&hosts[i], None)?;
        let mut value = current["value"].clone();
        value["tabs"] = json!([tab]);
        let request = id()?;
        setting(
            &hosts[i],
            Some(
                json!({"key":"mobile-home","value":value,"state":current["state"],"requestId":request}),
            ),
        )?;
        roots[i].enqueue_file(&epoch, &generation(roots[i])?, &request)
    };
    let left = edit(1, "welcome/main")?;
    let right = edit(
        2,
        if equal {
            "welcome/main"
        } else {
            "journal/main"
        },
    )?;
    let mut order = [(&b, left), (&c, right)];
    if reverse {
        order.reverse();
    }
    let (first, batch) = &order[0];
    let blob = &batch.units[0].changes[0].blobs[0];
    a.store_sync_object(blob, first.sync_object(blob)?)?;
    for (field, value) in [
        ("previousVersionId", json!(id()?)),
        ("requestDigest", json!("0".repeat(64))),
    ] {
        let bad = invalid_version(batch.clone(), first, field, value)?;
        assert!(
            hub.push(text(&session(first)?, "lease"), &[&bad], now() * 1000)
                .is_err()
        );
        assert_eq!(a.watermark(&epoch)?.0, 1);
    }
    let third = if equal {
        None
    } else {
        Some(edit(0, "tasks/main")?)
    };
    send(first, batch, "accepted")?;
    send(
        order[1].0,
        &order[1].1,
        if equal { "merged" } else { "conflict" },
    )?;
    for r in [&b, &c] {
        pull(r)?;
        pull(r)?;
    }
    if let Some(third) = third {
        let (old, stale) = a.mobile_heads()?.ok_or(BAD)?;
        assert_eq!(old["conflict"]["heads"].as_array().ok_or(BAD)?.len(), 2);
        send(&a, &third, "conflict")?;
        pull(&b)?;
        pull(&c)?;
        assert!(a.file_choice(&stale).is_err());
        let (snapshot, _) = a.mobile_heads()?.ok_or(BAD)?;
        assert_eq!(
            snapshot["conflict"]["heads"].as_array().ok_or(BAD)?.len(),
            3
        );
        for r in [&b, &c] {
            assert_eq!(r.mobile_heads()?.ok_or(BAD)?.0, snapshot);
        }
        let binding = json!({"role":"hub","epoch":epoch,"memberGeneration":generation(&a)?});
        let device = a.generation().device_id;
        a.inner.lock().unwrap().db[0].execute(
            "INSERT OR REPLACE INTO app_settings VALUES(?,'sync-v1-binding',?,?)",
            params![format!("device:{device}"), canonical(&binding)?, now()],
        )?;
        a.inner.lock().unwrap().refresh_publication()?;
        let request = id()?;
        let resolution = serde_json::value::to_raw_value(
            &json!({"key":"mobile-home","value":snapshot["conflict"]["branches"][0]["value"],"state":snapshot["state"],"resolution":{"heads":snapshot["conflict"]["heads"],"fingerprint":snapshot["state"]},"requestId":request}),
        )?;
        let response = hosts[0].api().invoke(
            &Default::default(),
            "platform.settings.shared.change",
            Some(&resolution),
        );
        assert_eq!(
            response.error.as_ref().map(|error| error.code()),
            Some("unknown")
        );
        let (generation, lease) = hub.local_publication(now() * 1000)?;
        let decision = a.enqueue_file(&epoch, &generation, &request)?;
        let blob = &decision.units[0].changes[0].blobs[0];
        for target in [&b, &c] {
            target.store_sync_object(blob, a.sync_object(blob)?)?;
        }
        let receipt = hub.push(&lease, &[&encode(&decision)?], now() * 1000)?;
        assert_eq!(receipt[0]["results"][0]["state"], "accepted");
        a.acknowledge(&epoch, &receipt[0])?;
        let stale = hosts[0].api().invoke(
            &Default::default(),
            "platform.settings.shared.change",
            Some(&resolution),
        );
        assert_eq!(
            stale.error.as_ref().map(|error| error.code()),
            Some("conflict")
        );
        pull(&b)?;
        pull(&c)?;
        for r in roots {
            assert!(r.mobile_heads()?.is_none());
        }
        let mirror = dir
            .path()
            .join("c/files/platform/settings/k-mobile-home.json");
        let original = fs::read(&mirror)?;
        fs::write(&mirror, b"external")?;
        let snapshot = setting(&hosts[2], None)?;
        let mut edited = snapshot["value"].clone();
        edited["tabs"] = json!(["calendar/main"]);
        let request = serde_json::value::to_raw_value(
            &json!({"key":"mobile-home","value":edited,"state":snapshot["state"],"requestId":id()?}),
        )?;
        let result = hosts[2].api().invoke(
            &Default::default(),
            "platform.settings.shared.change",
            Some(&request),
        );
        assert!(format!("{:?}", result.error).contains("external_change"));
        assert_eq!(fs::read(&mirror)?, b"external");
        fs::write(&mirror, original)?;
        let next = edit(2, "calendar/main")?;
        send(&c, &next, "accepted")?;
        pull(&b)?;
        pull(&c)?;
        for host in &hosts {
            assert_eq!(setting(host, None)?, setting(&hosts[0], None)?);
        }
    } else {
        for host in &hosts {
            assert_eq!(
                setting(host, None)?["value"]["tabs"],
                json!(["welcome/main"])
            );
        }
        for r in roots {
            assert!(r.mobile_heads()?.is_none());
        }
    }
    let fresh = join("fresh")?;
    for after in 0..a.watermark(&epoch)?.0 {
        let page = hub.pull(
            text(&session(&fresh)?, "lease"),
            Sequence(after),
            1,
            now() * 1000,
        )?;
        for u in page["entries"][0]["units"].as_array().ok_or(BAD)? {
            let original: Unit = serde_json::from_value(u["original"].clone())?;
            for blob in original.changes.iter().flat_map(|c| &c.blobs) {
                fresh.store_sync_object(blob, a.sync_object(blob)?)?;
            }
        }
        fresh.apply_page(&epoch, &page, &authors)?;
    }
    drop(fresh);
    let reopened = Arc::new(Root::open(
        &dir.path().join("fresh"),
        Intent::Resume { expected: &space },
        proof.clone(),
    )?);
    assert!(reopened.mobile_heads()?.is_none());
    let restored = shared(reopened, &dir.path().join("reopened"))?;
    assert_eq!(
        setting(&restored, None)?["value"],
        setting(&hosts[0], None)?["value"]
    );
    restored.close();
    for host in hosts {
        host.close();
    }
    Ok(())
}
#[test]
fn mobile_conflict_and_replay() -> Result<()> {
    scenario(false, false)
}
#[test]
fn mobile_reverse_and_replay() -> Result<()> {
    scenario(true, false)
}
#[test]
fn mobile_equal_siblings() -> Result<()> {
    scenario(false, true)
}
