use super::*;
use crate::workspace::tests::create;

static LARGE: Mutex<()> = Mutex::new(());
const FORMER_LIMIT: u64 = 512 << 20;
const BODY: &str = "Recovery across the former admission limit";

struct Local;
impl records::Authority for Local {
    fn current(&self) -> bool {
        true
    }
}

fn expand(dir: &Path, wal: bool, file: &str, draft: &str) -> Result<()> {
    for role in 0..ROLES.len() {
        if wal && role != 3 {
            continue;
        }
        let db = database::connect(dir, role, false)?;
        db.execute_batch("PRAGMA secure_delete=OFF;PRAGMA wal_autocheckpoint=0")?;
        db.execute_batch("CREATE TABLE expansion(body BLOB NOT NULL)")?;
        if wal {
            db.set_db_config(NO_CHECKPOINT, true)?;
            for _ in 0..65 {
                db.execute_batch(
                    "INSERT INTO expansion VALUES(zeroblob(8388608));DELETE FROM expansion",
                )?;
            }
        } else {
            db.execute_batch(
                "WITH RECURSIVE span(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM span WHERE n<129)
                 INSERT INTO expansion SELECT zeroblob(1048576) FROM span",
            )?;
        }
        db.execute_batch("DROP TABLE expansion")?;
        if role == 3 {
            db.execute(
                "INSERT INTO editor_recovery_drafts VALUES(?,?,?,'{}',2,0,0)",
                params![draft, file, id()?],
            )?;
        }
    }
    Ok(())
}

fn read_back(root: &Root, installation: &str, file: &str, draft: &str) -> Result<()> {
    let session = root.record_session("notes", installation, true, false, &Local)?;
    let note = session.execute("files.read", &encode(&json!({"fileId":file}))?)?;
    assert_eq!(note["contentBase64"], STANDARD.encode(BODY));
    assert_eq!(note["contentHash"], digest(BODY));
    assert!(
        root.inner.lock().unwrap().db[3]
            .prepare("SELECT 1 FROM editor_recovery_drafts WHERE draft_id=? AND document_id=? AND payload_json='{}'")?
            .exists(params![draft, file])?
    );
    Ok(())
}

fn database_sizes(dir: &Path) -> Result<Vec<u64>> {
    ROLES
        .iter()
        .map(|role| {
            Ok(open_file(&dir.join(format!("{role}.sqlite")))?
                .metadata()?
                .len())
        })
        .collect()
}

fn round_trip(wal: bool) -> Result<()> {
    let _slot = LARGE.lock().unwrap_or_else(|e| e.into_inner());
    let (parent, secrets, root) = create()?;
    let path = parent.path().join("active");
    let scratch = path.join("files/.platform/recovery");
    let generation = root.generation();
    let dir = generation.directory(&path);
    let file = id()?;
    let installation = id()?;
    let draft = id()?;
    root.record_session("notes", &installation, true, true, &Local)?
        .execute(
            "files.write",
            &encode(&json!({"requestId":id()?,"fileId":file,"expectedRevision":0,"text":BODY}))?,
        )?;
    drop(root);
    expand(&dir, wal, &file, &draft)?;
    let sizes = database_sizes(&dir)?;
    let total = sizes.iter().sum::<u64>();
    let journal = dir.join("runtime.sqlite-wal");
    let wal_bytes = if present(&journal)? {
        journal.metadata()?.len()
    } else {
        0
    };
    assert_eq!(wal_bytes > FORMER_LIMIT, wal);
    assert_eq!(total > FORMER_LIMIT, !wal);
    assert!(sizes.iter().all(|size| *size < FORMER_LIMIT));
    let baseline = entries(&scratch)?;
    let required = inspection_bytes(&dir)?;
    assert!(required >= total + wal_bytes);
    inspect(&path, &generation, true)?;
    assert_eq!(entries(&scratch)?, baseline);
    let intent = || Intent::Resume {
        expected: &generation.space_id,
    };
    let reopened = Root::open(&path, intent(), secrets.clone())?;
    read_back(&reopened, &installation, &file, &draft)?;
    let recovery_target = tempfile::tempdir()?;
    let archive = recovery_target.path().join("large.reeflat-backup");
    let target = recovery_target.path().join("restored");
    reopened.create_backup(&archive)?;
    if wal {
        let snapshot = reopened.ensure_pre_update(APP_VERSION)?;
        let rollback = reopened.restore_snapshot(&snapshot.id, snapshot.created_at)?;
        drop(reopened);
        let copy = Root::open(&rollback, intent(), secrets.clone())?;
        assert!(copy.offline());
        read_back(&copy, &installation, &file, &draft)?;
        eprintln!(
            "SNAPSHOT_SCALE {}",
            json!({"databaseBytes":total,"sourceWalBytes":wal_bytes,"verified":true,"rollbackOffline":true,"readBackSha256":digest(BODY),"draft":true})
        );
    } else {
        drop(reopened);
    }
    parent.close()?;
    fs::create_dir(&target)?;
    restore_backup(&archive, &target, secrets.as_ref())?;
    let restored_sizes = database_sizes(&generation.directory(&target))?;
    if !wal {
        assert!(restored_sizes.iter().sum::<u64>() > FORMER_LIMIT);
    }
    let restored = Root::open(&target, intent(), secrets)?;
    read_back(&restored, &installation, &file, &draft)?;
    eprintln!(
        "RECOVERY_SCALE {}",
        json!({
            "case":if wal {"single_wal"} else {"four_databases"},
            "walBytes":wal_bytes,"databaseBytes":sizes,"totalDatabaseBytes":total,
            "inspectionBytes":required,"inspect":true,"open":true,
            "backupBytes":archive.metadata()?.len(),"emptyTargetRestore":true,
            "restoredDatabaseBytes":restored_sizes,"readBackSha256":digest(BODY),
            "runtimeDraftRecovered":true,"checkResidue":0
        })
    );
    Ok(())
}

#[test]
fn large_wal_round_trip() -> Result<()> {
    round_trip(true)
}

#[test]
fn large_databases_round_trip() -> Result<()> {
    round_trip(false)
}

#[test]
fn inspection_storage_preserves_sources() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let path = parent.path().join("active");
    let scratch = path.join("files/.platform/recovery");
    let generation = root.generation();
    let dir = generation.directory(&path);
    let installation = id()?;
    let request = id()?;
    let file = id()?;
    let session = root.record_session("notes", &installation, true, true, &Local)?;
    session.execute(
        "files.upload.begin",
        &encode(&json!({"requestId":request,"fileId":file,"expectedRevision":0,"totalBytes":13}))?,
    )?;
    let pending = session.execute(
        "files.upload.append",
        &encode(&json!({"requestId":request,"revision":0,"offset":0,"text":"draft"}))?,
    )?;
    drop(session);
    drop(root);
    let baseline = entries(&scratch)?;
    let hashes = || {
        entries(&dir)?
            .into_iter()
            .map(|source| Ok((file_id(&source)?, hash_file(&source)?)))
            .collect::<Result<Vec<_>>>()
    };
    let originals = hashes()?;
    let required = inspection_bytes(&dir)?;
    for _ in 0..3 {
        assert_eq!(
            inspect_with_space(&path, &generation, true, &scratch, required - 1),
            Err(NO_SPACE)
        );
        assert_eq!(entries(&scratch)?, baseline);
        assert_eq!(hashes()?, originals);
    }
    let state = dir.join("state.sqlite");
    let original = fs::read(&state)?;
    fs::write(&state, b"broken")?;
    let broken = hashes()?;
    for _ in 0..3 {
        assert_eq!(inspect(&path, &generation, true), Err(BAD));
        assert_eq!(entries(&scratch)?, baseline);
        assert_eq!(hashes()?, broken);
    }
    fs::write(&state, original)?;
    let reopened = Root::open(&path, Intent::Resume { expected: "" }, secrets)?;
    let session = reopened.record_session("notes", &installation, true, true, &Local)?;
    let state = session.execute(
        "files.upload.state",
        &encode(&json!({"requestId":request}))?,
    )?;
    assert_eq!(state, pending);
    eprintln!(
        "RECOVERY_SCALE {}",
        json!({
            "case":"inspection_storage","inspectionBytes":required,"availableBytes":required-1,
            "error":NO_SPACE.0,"shortageAttempts":3,"corruptAttempts":3,
            "sourcesUnchanged":true,"checkResidue":0,"pendingBytes":state["receivedBytes"]
        })
    );
    Ok(())
}
