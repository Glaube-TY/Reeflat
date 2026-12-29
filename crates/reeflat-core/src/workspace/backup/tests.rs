use super::*;
use crate::workspace::tests::create;

#[test]
fn peak_follows_live_copies() -> Result<()> {
    let files = 1u64 << 34;
    assert_eq!(
        archive_peak(files, 100, &[10, 300, 30, 50])?,
        files + 390 + 200
    );
    assert_eq!(archive_peak(1, 1, &[10, 300, 30, 50])?, 610);
    assert_eq!(archive_peak(u64::MAX, 1, &[1]), Err(SPACE));
    assert_eq!(archive_peak(0, u64::MAX, &[1]), Err(SPACE));
    Ok(())
}

#[test]
fn large_zip_directory_sentinels() -> Result<()> {
    let start = 1u64 << 34;
    let mut tail = [0u8; 98];
    tail[..4].copy_from_slice(b"PK\x06\x06");
    tail[56..60].copy_from_slice(b"PK\x06\x07");
    tail[72] = 1;
    tail[76..88].copy_from_slice(b"PK\x05\x06\0\0\0\0\x03\0\x03\0");
    tail[88..96].fill(255);
    for (address, value) in [
        (4, 44),
        (24, 3),
        (32, 3),
        (40, 320),
        (48, start),
        (64, start + 320),
    ] {
        tail[address..address + 8].copy_from_slice(&value.to_le_bytes());
    }
    assert_eq!(directory_start(&tail, start + 418)?, start);
    tail[32] = 4;
    assert_eq!(directory_start(&tail, start + 418), Err(BAD));
    Ok(())
}
#[test]
fn projection_change_aborts_before_publish() -> Result<()> {
    let (home, _, root) = create()?;
    let projection = home.path().join("active/files/change");
    let archive = home.path().join("cut.zip");
    fs::write(&projection, b"original")?;
    let cut = Cut::capture(&root.inner)?;
    let result = cut.archive().write(
        &archive,
        false,
        || {
            assert!(root.inner.try_lock().is_ok());
            fs::write(&projection, b"replacement").unwrap();
        },
        |_, _, _| Ok(()),
    );
    assert_eq!(result, Err(CHANGED));
    assert!(!archive.exists());
    assert_eq!(fs::read(projection)?, b"replacement");
    Ok(())
}

fn streamed_roundtrip(count: usize) -> Result<BackupMetadata> {
    let started = std::time::Instant::now();
    let (home, keys, root) = create()?;
    let space = home.path().join("active");
    let target = home.path().join("recovered");
    let output = home.path().join("archive.zip");
    let folder = space.join("files/streams");
    fs::create_dir(&folder)?;
    let title = "测".repeat(49);
    let name = |i: usize| format!("{:04}/{title}-{i:08}", i / 1024);
    for i in 0..count {
        let path = folder.join(name(i));
        if i % 1024 == 0 {
            fs::create_dir(path.parent().unwrap())?;
        }
        fs::write(path, (i as u64).to_le_bytes())?;
    }
    let generation = root.generation();
    let welcome = root.initial_workspace()?;
    let generated = started.elapsed().as_millis();
    let metadata = root.create_backup(&output)?;
    assert!(metadata.files_count >= count);
    let archived = started.elapsed().as_millis();
    let archive_bytes = output.metadata()?.len();
    fs::create_dir(&target)?;
    assert_eq!(root.prepare_restore(&output, &target)?, metadata);
    let restored = started.elapsed().as_millis();
    drop(root);
    let recovered = Root::open(
        &target,
        Intent::Resume {
            expected: &generation.space_id,
        },
        keys,
    )?;
    assert_eq!(recovered.generation(), generation);
    assert_eq!(recovered.initial_workspace()?, welcome);
    let copies = target.join("files/streams");
    for i in 0..count {
        assert_eq!(fs::read(copies.join(name(i)))?, (i as u64).to_le_bytes());
    }
    eprintln!(
        "BACKUP_SCALE {}",
        json!({"generatedMembers":count,"members":metadata.files_count,"indexBytes":metadata.member_index.bytes,"indexSha256":metadata.member_index.sha256,"zipBytes":archive_bytes,"containerEntries":3,"checkedMembers":count,"businessRead":true,"generateMs":generated,"archiveMs":archived-generated,"restoreMs":restored-archived,"readMs":started.elapsed().as_millis()-restored})
    );
    Ok(metadata)
}

#[test]
fn streamed_backup_small() -> Result<()> {
    streamed_roundtrip(31).map(drop)
}

#[test]
#[ignore = "writes and reads over half a million files"]
fn streamed_backup_scale() -> Result<()> {
    let report = streamed_roundtrip(262145)?;
    assert!(report.files_count > 262144 && report.member_index.bytes > 64 << 20);
    Ok(())
}

fn adversarial_package(
    path: &Path,
    source: &BackupMetadata,
    paths: &[&str],
    body: &[u8],
    variant: &str,
) -> Result<()> {
    let mut index = vec![];
    let mut meta: BackupMetadata = serde_json::from_slice(&encode(source)?)?;
    for name in paths {
        index.extend(encode(&Member {
            path: name.to_string(),
            bytes: if variant == "overflow" { u64::MAX } else { 1 },
            sha256: digest(b"a"),
        })?);
        index.push(10);
    }
    meta.files_count = paths.len();
    meta.member_index.bytes = index.len() as u64;
    meta.member_index.sha256 = digest(&index);
    if variant == "index" {
        index[0] ^= 1;
    }
    let mut writer = ZipWriter::new(File::create_new(path)?);
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .large_file(true);
    writer.start_file(PAYLOAD, options)?;
    writer.write_all(body)?;
    if variant != "missing" {
        writer.start_file(INDEX, options)?;
        writer.write_all(&index)?;
    }
    if variant == "extra" {
        writer.start_file("second-payload.bin", options)?;
        writer.write_all(body)?;
    }
    writer.start_file(META, options)?;
    writer.write_all(&encode(&meta)?)?;
    writer.finish()?;
    Ok(())
}

#[test]
fn streaming_backup_rejects_invalid_input_before_activation() -> Result<()> {
    let (home, keys, root) = create()?;
    let file = home.path().join("clean.zip");
    let meta = root.create_backup(&file)?;
    let expected = recovery::hash_file(&file)?;
    let target = home.path().join("target");
    fs::create_dir(&target)?;
    let cases = [
        ("traversal", "files/../../outside", "files/safe"),
        ("case", "files/Name", "files/name"),
        ("directory_case", "files/Dir/a", "files/dir/b"),
        ("duplicate", "files/alias", "files/alias"),
        ("file_directory", "files/a", "files/a/b"),
        ("server", "files/.platform/server.key", "files/b"),
        (
            "quarantine",
            "database/generations/01a28dac-96f5-7799-9c5a-df1df77d6535/maintenance-quarantine",
            "files/b",
        ),
        ("missing", "files/a", "files/b"),
        ("extra", "files/a", "files/b"),
        ("overflow", "files/a", "files/b"),
        ("index", "files/a", "files/b"),
        ("size", "files/a", "files/b"),
        ("content", "files/a", "files/b"),
    ];
    for (kind, first, second) in cases {
        let path = home.path().join(format!("{kind}.zip"));
        let body: &[u8] = match kind {
            "size" => b"a",
            "content" => b"ab",
            _ => b"aa",
        };
        adversarial_package(&path, &meta, &[first, second], body, kind)?;
        let result = restore_backup(&path, &target, keys.as_ref());
        assert!(result.is_err(), "{kind}");
        assert!(entries(&target)?.is_empty());
        assert!(!home.path().join("outside").exists());
        if matches!(
            kind,
            "case"
                | "directory_case"
                | "duplicate"
                | "traversal"
                | "file_directory"
                | "server"
                | "quarantine"
        ) {
            assert_eq!(result, Err(UNSAFE), "{kind}");
        }
    }
    let mut truncated = fs::read(&file)?;
    truncated.pop();
    let tail = home.path().join("truncated.zip");
    fs::write(&tail, truncated)?;
    assert!(restore_backup(&tail, &target, keys.as_ref()).is_err());
    assert!(entries(&target)?.is_empty());
    let outside = home.path().join("outside");
    fs::create_dir(&outside)?;
    let alias = home.path().join("active/files/alias");
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(&outside, &alias)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &alias)?;
    let bad_output = home.path().join("bad.zip");
    let result = root.create_backup(&bad_output);
    #[cfg(windows)]
    fs::remove_dir(&alias)?;
    #[cfg(unix)]
    fs::remove_file(&alias)?;
    assert_eq!(result, Err(UNSAFE));
    assert!(!bad_output.exists() && entries(&outside)?.is_empty());
    assert_eq!(expected, recovery::hash_file(&file)?);
    eprintln!(
        "BACKUP_SAFETY {}",
        json!({"rejected":cases.map(|v|v.0),"truncatedRejected":true,"symlinkRejected":true,"targetActivated":false,"sourcePreserved":true})
    );
    Ok(())
}
