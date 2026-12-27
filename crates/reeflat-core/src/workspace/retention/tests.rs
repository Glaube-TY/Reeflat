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
