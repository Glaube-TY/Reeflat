use super::*;
use crate::workspace::tests::create;

fn place(base: &Path, category: &str, contents: &str) -> Result<PathBuf> {
    let parent = base.join("files/.platform").join(category);
    fs::create_dir_all(&parent)?;
    let path = parent.join(digest(contents));
    write_new(&path, contents.as_bytes())?;
    Ok(path)
}

#[test]
fn age_reference_observer_and_inflight_changes() -> Result<()> {
    let (home, _, root) = create()?;
    let base = home.path().join("active");
    let g = root.generation();
    let temporary = place(&base, "attachment-staging", "stage")?;
    let orphan = place(&base, "attachments", "unreachable")?;
    let transfer = place(&base, "transfers", "raw")?;
    let kept = place(&base, "attachments", "sole")?;
    let key = digest("sole");
    let reference = base
        .join("files/.platform/transfers")
        .join(format!("{key}.ref"));
    write_new(
        &reference,
        format!(".platform/attachments/{key}").as_bytes(),
    )?;
    let versions = base.join("files/notes/.reeflat/versions");
    fs::create_dir_all(&versions)?;
    let version = id()?;
    write_new(&versions.join(&version), b"branch")?;
    write_new(
        &reference.with_file_name(format!("{}.ref", digest("branch"))),
        format!("notes/.reeflat/versions/{version}").as_bytes(),
    )?;
    assert_eq!(
        resolve_object(&base, reference.with_extension(""), &key)?,
        kept
    );
    assert_eq!(root.maintenance(true)["candidates"], 3);
    assert!(!g.directory(&base).join("sync.sqlite").exists());
    let start = now();
    let monotonic = std::time::Instant::now();
    let at = |day: i64| monotonic + Duration::from_secs(day.max(0) as u64 * DAY as u64 + 1);
    for day in [-80, 6, 7, 29] {
        let result = root.maintain(true, start + day * DAY, at(day), |_| Ok(false))?;
        assert_eq!(result["removed"], i32::from(day == 7));
        assert_eq!(temporary.exists(), day < 7);
        assert!(transfer.exists() && orphan.exists());
    }
    let backup = root.snapshot_writer.lock().unwrap();
    assert_eq!(root.maintenance(true)["reason"], "busy");
    drop(backup);
    let lease = open_file(&orphan)?;
    lease.try_lock_shared().unwrap();
    let result = root.maintain(true, start + 30 * DAY, at(30), |_| Ok(false))?;
    assert_eq!(result["removed"], 1);
    assert!(orphan.exists() && !transfer.exists());
    drop(lease);
    let result = root.maintain(true, start + 31 * DAY, at(31), |_| Ok(false))?;
    assert_eq!(result["removedBytes"], "11");
    assert!(kept.exists() && versions.join(version).exists() && !orphan.exists());
    assert!(!g.directory(&base).join("sync.sqlite").exists());
    let _ = place(&base, "attachments", "race")?;
    let cut = Cut::begin(&root)?;
    let db = database::connect(&g.directory(&base), 3, false)?;
    db.execute(
        "INSERT INTO sparse_uploads VALUES('request','s','d','a','v','o',?,4,4,?,'stage',0)",
        params![digest("race"), digest("race")],
    )?;
    assert_eq!(cut.validate(&root.inner.lock().unwrap()), Err(CHANGED));
    assert_eq!(root.maintenance(false)["candidates"], 0);
    Ok(())
}
#[test]
fn unchanged_timestamp_does_not_authorize_removal() -> Result<()> {
    let (home, _, root) = create()?;
    let base = home.path().join("active");
    let folder = root.generation().directory(&base);
    let source = place(&base, "attachments", "keep")?;
    let pin = Pin::new(source.parent().ok_or(UNSAFE)?)?;
    assert_eq!(root.maintenance(false)["candidates"], 1);
    let cut = Cut::begin(&root)?;
    cut.candidates(|_| Ok(false))?;
    let prior = cut.resume(&pages::claim(&root)?)?;
    prior.verify(&folder)?;
    let record = Removal {
        relative: format!(".platform/attachments/{}", digest("keep")),
        stamp: pin.placement_key(&source)?,
        bytes: 4,
        hash: digest("keep"),
    };
    let modified = source.metadata()?.modified()?;
    fs::write(&source, b"edit")?;
    File::options()
        .write(true)
        .open(&source)?
        .set_modified(modified)?;
    assert_eq!(pin.placement_key(&source)?, record.stamp);
    assert_eq!(cut.isolate(&root, &record, &pin, &prior), Err(CHANGED));
    assert_eq!(fs::read(&source)?, b"edit");
    assert!(!folder.join(INTENT).exists() && !folder.join(QUARANTINE).exists());

    let pages = folder.join(pages::PAGES);
    let page = File::options().write(true).open(&pages)?;
    assert!(page.try_lock().is_err());
    let modified = page.metadata()?.modified()?;
    if page.set_len(0).is_ok() {
        page.set_modified(modified)?;
        drop(page);
        assert_eq!(prior.verify(&folder), Err(CHANGED));
    } else {
        assert_eq!(page.metadata()?.len(), 40);
        prior.verify(&folder)?;
    }
    assert_eq!(fs::read(&source)?, b"edit");
    Ok(())
}

#[test]
fn deep_rename_never_overwrites_the_destination() -> Result<()> {
    let home = tempfile::tempdir()?;
    let mut folder = home.path().to_owned();
    for _ in 0..8 {
        folder.push(id()?)
    }
    fs::create_dir_all(&folder)?;
    let source = folder.join("original");
    let target = folder.join("other");
    write_new(&source, b"first")?;
    move_private(&source, &target)?;
    write_new(&source, b"second")?;
    assert!(move_private(&source, &target).is_err());
    assert_eq!(fs::read(target)?, b"first");
    assert_eq!(fs::read(source)?, b"second");
    Ok(())
}

#[test]
fn interrupted_quarantine_restores_only_the_proven_original() -> Result<()> {
    for moved in [false, true] {
        let (home, proof, root) = create()?;
        let base = home.path().join("active");
        let g = root.generation();
        let parent = g.directory(&base);
        let file = place(&base, "attachments", "return")?;
        let cut = Cut::begin(&root)?;
        let record = Removal {
            relative: format!(".platform/attachments/{}", digest("return")),
            stamp: Pin::new(file.parent().ok_or(UNSAFE)?)?.placement_key(&file)?,
            bytes: 6,
            hash: digest("return"),
        };
        cut.save(INTENT, &record)?;
        if moved {
            fs::rename(&file, parent.join(QUARANTINE))?;
        }
        drop(cut);
        drop(root);
        let _again = Root::open(
            &base,
            Intent::Resume {
                expected: &g.space_id,
            },
            proof,
        )?;
        assert_eq!(fs::read(file)?, b"return");
        assert!(!parent.join(INTENT).exists() && !parent.join(QUARANTINE).exists());
    }
    Ok(())
}

#[test]
fn paged_ledger_over_128_mib() -> Result<()> {
    let (home, proof, root) = create()?;
    let base = home.path().join("active");
    let path = place(&base, "attachments", "one survivor")?;
    let generation = root.generation();
    let folder = generation.directory(&base);
    let start = now();
    let tick = std::time::Instant::now();
    let cut = Cut::begin(&root)?;
    cut.candidates(|_| Ok(false))?;
    let live: [u8; 32] = cut
        .survey
        .query_row("SELECT fingerprint FROM candidates", [], |r| r.get(0))?;
    let mut pages = pages::Writer::new(&cut.stage.path)?;
    let others = (128_u64 << 20) / 40;
    let mut fingerprint = [0; 32];
    if live[0] == 0 {
        pages.append(&live, 28 * DAY)?;
        fingerprint[0] = 1;
    }
    for index in 0..others {
        fingerprint[24..].copy_from_slice(&index.to_be_bytes());
        pages.append(&fingerprint, 20 * DAY)?;
    }
    if live[0] != 0 {
        pages.append(&live, 28 * DAY)?;
    }
    pages.publish(&cut, start)?;
    drop(cut);
    let bytes = fs::metadata(folder.join(pages::PAGES))?.len();
    let sealed = read(&folder.join(LEDGER), 16 << 10)?;
    let plain = proof.unprotect(&scope(&generation, LEDGER), &sealed)?;
    let root_info: Value = serde_json::from_slice(&plain)?;
    assert!(plain.len() < 1024 && bytes > 128 << 20);
    assert_eq!(bytes, (others + 1) * 40);
    assert_eq!(root_info["count"], others + 1);
    let advance = |day: i64| {
        root.maintain(
            true,
            start + day * DAY,
            tick + Duration::from_secs((day * DAY) as u64 + 1),
            |_| Ok(false),
        )
    };
    let first = advance(1)?;
    assert_eq!(first["oldestSeconds"], 29 * DAY);
    assert_eq!(first["removed"], 0);
    assert!(path.exists());
    let second = advance(2)?;
    assert_eq!(second["removed"], 1);
    assert!(!path.exists());
    eprintln!(
        "{}",
        json!({"retention":"paged_ledger_over_128_mib","bytes":bytes,
               "entries":root_info["count"],"pages":root_info["pages"],
               "protectedInputBytes":plain.len(),"elapsedMs":tick.elapsed().as_millis(),
               "first":first,"second":second})
    );
    Ok(())
}

#[test]
fn damaged_ledger_and_barrier_restart_age() -> Result<()> {
    let (home, _, root) = create()?;
    let base = home.path().join("active");
    let generation = root.generation();
    let folder = generation.directory(&base);
    let path = place(&base, "attachments", "keep")?;
    let ledger = folder.join(LEDGER);
    let pages = folder.join(pages::PAGES);
    let start = now();
    let tick = std::time::Instant::now();
    let advance = |day: i64| {
        root.maintain(
            true,
            start + day * DAY,
            tick + Duration::from_secs((day * DAY) as u64),
            |_| Ok(false),
        )
    };
    assert_eq!(advance(0)?["candidates"], 1);
    let mut day = 0;
    for fault in [
        "missing",
        "truncated",
        "tampered",
        "root",
        "barrier",
        "migration",
    ] {
        day += 29;
        assert_eq!(advance(day)?["oldestSeconds"], 29 * DAY);
        day += 1;
        match fault {
            "missing" => fs::remove_file(&pages)?,
            "truncated" => fs::write(&pages, [0; 39])?,
            "tampered" => {
                let mut body = fs::read(&pages)?;
                body[32] ^= 1;
                fs::write(&pages, body)?;
            }
            "root" => fs::write(&ledger, b"unknown")?,
            "barrier" => {
                let result = root.maintain(
                    true,
                    start + day * DAY,
                    tick + Duration::from_secs((day * DAY) as u64),
                    |_| {
                        root.inner.lock().unwrap().maintenance_guard = Some(|_| Ok(false));
                        Ok(false)
                    },
                );
                assert_eq!(result, Err(IN_USE));
                root.inner.lock().unwrap().maintenance_guard = None;
            }
            "migration" => {
                let scope = format!("device:{}", generation.device_id);
                root.inner.lock().unwrap().db[0].execute(
                    "INSERT INTO app_settings VALUES(?,'sync-mode-switch','{}',1)",
                    [&scope],
                )?;
                assert_eq!(advance(day), Err(IN_USE));
                root.inner.lock().unwrap().db[0].execute(
                    "DELETE FROM app_settings WHERE scope=? AND setting_key='sync-mode-switch'",
                    [&scope],
                )?;
            }
            _ => unreachable!(),
        }
        let fresh = advance(day)?;
        assert_eq!(fresh["removed"], 0);
        assert_eq!(fresh["oldestSeconds"], 0);
        assert_eq!(fs::read(&path)?, b"keep");
        eprintln!("{}", json!({"retention":fault,"fresh":fresh}));
    }
    let cut = Cut::begin(&root)?;
    let record = Removal {
        relative: format!(".platform/attachments/{}", digest("keep")),
        stamp: Pin::new(path.parent().ok_or(UNSAFE)?)?.placement_key(&path)?,
        hash: digest("keep"),
        bytes: 4,
    };
    cut.save(INTENT, &record)?;
    move_private(&path, &folder.join(QUARANTINE))?;
    fs::remove_file(pages)?;
    assert_eq!(advance(day + 50), Err(IN_USE));
    assert_eq!(fs::read(folder.join(QUARANTINE))?, b"keep");
    assert!(folder.join(INTENT).exists());
    eprintln!(
        "{}",
        json!({"retention":"quarantine","journal":true,"heldBytes":4})
    );
    Ok(())
}
