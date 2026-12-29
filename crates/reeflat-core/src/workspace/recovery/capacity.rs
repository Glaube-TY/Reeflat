use super::*;
use crate::workspace::tests::{Proof, create};

const OLD_STATE: &str = "80b8f4a0adb62cff99883d28de3db23bda4e109c9452cad74ef92a9c03a390df";
const OLD_RUNTIME: &str = "d7bddc085565951f45314f0624251bf576016b0a0d8aa5f6f0138cf88583697d";

struct Local;
impl records::Authority for Local {
    fn current(&self) -> bool {
        true
    }
}

struct BoundedRoot {
    parent: tempfile::TempDir,
    secrets: Arc<Proof>,
    generation: Generation,
    installation: String,
    pending: Value,
    contents: Vec<Vec<Value>>,
}

fn contents(state: &Connection, runtime: &Connection) -> Result<Vec<Vec<Value>>> {
    let mut snapshot = Vec::new();
    for table in [
        "local_commits",
        "local_commit_edits",
        "managed_file_versions",
        "sparse_records",
        "sparse_assets",
        "sparse_attachments",
        "sparse_objects",
    ] {
        let records = rows(
            state,
            &format!("SELECT rowid AS original_row,* FROM {table} ORDER BY rowid"),
        )?;
        assert!(!records.is_empty(), "{table}");
        snapshot.push(records);
    }
    let pending = rows(
        runtime,
        "SELECT rowid AS original_row,* FROM sparse_uploads",
    )?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["received"], 1);
    snapshot.push(pending);
    Ok(snapshot)
}

impl BoundedRoot {
    fn prepare() -> Result<Self> {
        let (parent, secrets, root) = create()?;
        let generation = root.generation();
        let installation = id()?;
        let attachment = id()?;
        let first = id()?;
        let pending = json!({
            "requestId":id()?,"expectedRevision":1,"predecessor":first,
            "manifest":{"attachmentId":attachment,"versionId":id()?,"objectId":id()?,
                "sha256":digest(b"new"),"layout":"whole","bytes":3},
            "offset":0,"name":"version.txt","mime":"text/plain","contentBase64":STANDARD.encode(b"n")
        });
        {
            let session = root.record_session("notes", &installation, true, true, &Local)?;
            session.execute("data.create", &encode(&json!({
                "requestId":id()?,"typeKey":"entries","entityId":id()?,"values":{"title":"preserved"}
            }))?)?;
            session.execute(
                "files.write",
                &encode(&json!({
                    "requestId":id()?,"fileId":id()?,"expectedRevision":0,"text":"retained"
                }))?,
            )?;
            session.execute("data.attachment.write", &encode(&json!({
                "requestId":id()?,"expectedRevision":0,
                "manifest":{"attachmentId":attachment,"versionId":first,"objectId":id()?,
                    "sha256":digest(b"old"),"layout":"whole","bytes":3},
                "offset":0,"name":"version.txt","mime":"text/plain","contentBase64":STANDARD.encode(b"old")
            }))?)?;
            assert_eq!(
                session.execute("data.attachment.write", &encode(&pending)?)?["received"],
                1
            );
        }
        drop(root);
        let path = parent.path().join("active");
        let directory = generation.directory(&path);
        let contents = {
            let state = database::connect(&directory, 1, false)?;
            let index = database::connect(&directory, 2, false)?;
            let runtime = database::connect(&directory, 3, false)?;
            database::create_bounded_table(&state, 1)?;
            database::create_bounded_table(&runtime, 3)?;
            state.execute("UPDATE sparse_objects SET rowid=37", [])?;
            runtime.execute("UPDATE sparse_uploads SET rowid=49", [])?;
            state.execute(
                "UPDATE shared_state_schema_identity SET schema_shape_fingerprint=?",
                [OLD_STATE],
            )?;
            index.execute(
                "UPDATE index_metadata SET source_shape_fingerprint=?",
                [OLD_STATE],
            )?;
            index.execute("INSERT INTO domain_search_metadata VALUES('notes',?,?,'provider','shape','{}','{}','{}','built',?)", params![generation.state_id,OLD_STATE,now()])?;
            assert_eq!(digest(canonical(&database::shape(&state)?)?), OLD_STATE);
            assert_eq!(digest(canonical(&database::shape(&runtime)?)?), OLD_RUNTIME);
            for (role, db) in [(1, &state), (2, &index), (3, &runtime)] {
                database::verify_known(db, role, &generation)?;
                assert!(database::verify(db, role, &generation).is_err());
            }
            contents(&state, &runtime)?
        };
        let proof = clean(&path, &generation, &read(&path.join("reeflat.json"), 4096)?)?;
        let scope = scope_with_state(
            &path,
            &database::bounded_schema(include_str!("../state.sql")),
            database::previous_index_sql(),
            &database::bounded_schema(&database::previous_runtime_sql()),
        );
        let seal = secrets.protect(&scope, &encode(&proof)?)?;
        replace(&path.join(CLEAN), &[HEADER, &seal].concat())?;
        assert!(!snapshot_pending(&path, &generation, secrets.as_ref()));
        Ok(Self {
            parent,
            secrets,
            generation,
            installation,
            pending,
            contents,
        })
    }

    fn path(&self) -> PathBuf {
        self.parent.path().join("active")
    }

    fn resume(&self) -> Result<Root> {
        Root::open(
            &self.path(),
            Intent::Resume {
                expected: &self.generation.space_id,
            },
            self.secrets.clone(),
        )
    }

    fn verify_upgrade(&self, root: &Root) -> Result<()> {
        assert_eq!(root.generation(), self.generation);
        let stores = root.inner.lock().unwrap();
        for (role, db) in stores.db.iter().enumerate() {
            database::verify(db, role, &self.generation)?;
        }
        assert_eq!(contents(&stores.db[1], &stores.db[3])?, self.contents);
        assert_eq!(stores.db[2].query_row("SELECT source_shape_fingerprint FROM domain_search_metadata WHERE owner_domain_key='notes'", [], |r| r.get::<_, String>(0))?, database::STATE);
        Ok(())
    }
}

#[test]
fn bounded_clean_proof_restores_manifest_and_resumes_attachment() -> Result<()> {
    let space = BoundedRoot::prepare()?;
    let path = space.path();
    let manifest = path.join("reeflat.json");
    let original = read(&manifest, 4096)?;
    fs::remove_file(&manifest)?;
    let root = Root::open(
        &path,
        Intent::Select {
            expected: &space.generation.space_id,
            confirm: &|kind| kind == "restore_manifest",
        },
        space.secrets.clone(),
    )?;
    assert_eq!(read(&manifest, 4096)?, original);
    space.verify_upgrade(&root)?;
    let mut request = space.pending.clone();
    request["offset"] = json!(1);
    request["contentBase64"] = json!(STANDARD.encode(b"ew"));
    {
        let session = root.record_session("notes", &space.installation, true, true, &Local)?;
        assert_eq!(
            session.execute("data.attachment.write", &encode(&request)?)?["complete"],
            true
        );
    }
    drop(root);
    let reopened = space.resume()?;
    let session = reopened.record_session("notes", &space.installation, true, true, &Local)?;
    for (version, expected) in [
        (&request["predecessor"], b"old"),
        (&request["manifest"]["versionId"], b"new"),
    ] {
        let reply = session.execute(
            "data.attachment.read",
            &encode(&json!({
                "attachmentId":request["manifest"]["attachmentId"],"versionId":version,"offset":0
            }))?,
        )?;
        assert_eq!(reply["contentBase64"], STANDARD.encode(expected));
        assert_eq!(reply["sha256"], digest(expected));
    }
    Ok(())
}

#[test]
fn bounded_upgrade_rolls_back_and_reopens_between_databases() -> Result<()> {
    for (role, failure) in [
        (
            1,
            "CREATE TEMP TRIGGER stop_upgrade BEFORE UPDATE ON main.shared_state_schema_identity BEGIN SELECT RAISE(ABORT,'interrupted'); END",
        ),
        (3, "PRAGMA query_only=ON"),
        (
            2,
            "CREATE TEMP TRIGGER stop_upgrade BEFORE UPDATE ON main.index_metadata BEGIN SELECT RAISE(ABORT,'interrupted'); END",
        ),
    ] {
        let space = BoundedRoot::prepare()?;
        let g = &space.generation;
        let directory = g.directory(&space.path());
        let connections = database::connections(&directory, false)?;
        connections[role].execute_batch(failure)?;
        let [_, state, index, runtime] = connections;
        assert!(database::upgrade_connections(state, index, runtime, g).is_err());
        {
            let [_, state, index, runtime] = database::connections(&directory, false)?;
            assert_eq!(contents(&state, &runtime)?, space.contents);
            for (db, i, migrated) in [
                (&state, 1, role != 1),
                (&runtime, 3, role == 2),
                (&index, 2, false),
            ] {
                database::verify_known(db, i, g)?;
                assert_eq!(database::verify(db, i, g).is_ok(), migrated);
            }
        }
        space.verify_upgrade(&space.resume()?)?;
        space.verify_upgrade(&space.resume()?)?;
    }
    Ok(())
}

#[test]
fn bounded_unknown_schema_or_forged_identity_leave_originals_intact() -> Result<()> {
    for (role, sql) in [
        (3, "ALTER TABLE sparse_uploads ADD COLUMN unexpected TEXT"),
        (
            1,
            "UPDATE shared_state_schema_identity SET schema_shape_fingerprint=lower(hex(zeroblob(32)))",
        ),
    ] {
        let space = BoundedRoot::prepare()?;
        let path = space.path();
        let directory = space.generation.directory(&path);
        database::connect(&directory, role, false)?.execute_batch(sql)?;
        let images = || -> Result<_> {
            let mut hashes = Vec::new();
            for role in ROLES {
                hashes.push(hash_file(&directory.join(format!("{role}.sqlite")))?);
            }
            for name in ["reeflat.json", CLEAN] {
                hashes.push(hash_file(&path.join(name))?);
            }
            hashes.push(hash_file(
                &path
                    .join("files/.platform/attachments")
                    .join(digest(b"old")),
            )?);
            Ok(hashes)
        };
        let before = images()?;
        assert_eq!(space.resume().err(), Some(BAD));
        assert_eq!(images()?, before);
    }
    Ok(())
}

#[test]
fn previous_uploads_keep_binary_prefix_and_fail_closed_on_damage() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let generation = root.generation();
    drop(root);
    let path = parent.path().join("active");
    let directory = generation.directory(&path);
    let prefix = b"\0\xffx";
    let owner = id()?;
    let connect = || database::connect(&directory, 3, false);
    {
        let runtime = connect()?;
        database::create_previous_upload_table(&runtime)?;
        for (row, total, bytes) in [(41, 5, prefix.as_slice()), (42, 0, &[][..])] {
            runtime.execute(
                "INSERT INTO plugin_file_uploads(rowid,request_id,installation_id,module_key,file_id,version_id,object_id,expected_revision,total_bytes,revision,received_bytes,content_hash,file_extension,body,created_at)
                 VALUES(?,?,?,'notes',?,?,?,2,?,3,?,?,'md',?,?)",
                params![row,id()?,owner,id()?,id()?,id()?,total,bytes.len(),digest(bytes),bytes,now()],
            )?;
        }
        database::verify_known(&runtime, 3, &generation)?;
        runtime.execute(
            "UPDATE plugin_file_uploads SET content_hash='' WHERE rowid=41",
            [],
        )?;
    }
    assert_eq!(
        database::upgrade_history(&directory, &generation).err(),
        Some(BAD)
    );
    connect()?.execute(
        "UPDATE plugin_file_uploads SET content_hash=? WHERE rowid=41 AND body=?",
        params![digest(prefix), prefix.as_slice()],
    )?;
    let proof = clean(&path, &generation, &read(&path.join("reeflat.json"), 4096)?)?;
    let scope = scope_with_state(
        &path,
        include_str!("../state.sql"),
        include_str!("../index.sql"),
        &database::previous_runtime_sql(),
    );
    let seal = secrets.protect(&scope, &encode(&proof)?)?;
    clean_proof(&path, secrets.as_ref(), &seal)?;
    database::upgrade_history(&directory, &generation)?;
    let mut runtime = connect()?;
    database::verify(&runtime, 3, &generation)?;
    assert_eq!(
        rows(
            &runtime,
            "SELECT u.rowid AS original,revision,received_bytes AS received,hex(body) AS content FROM plugin_file_uploads u JOIN plugin_file_buffers USING(request_id) ORDER BY u.rowid"
        )?,
        vec![
            json!({"original":41,"revision":3,"received":3,"content":"00FF780000"}),
            json!({"original":42,"revision":3,"received":0,"content":""})
        ]
    );
    for damage in [
        "DELETE FROM plugin_file_buffers",
        "UPDATE plugin_file_buffers SET body=zeroblob(5) WHERE length(body)>0",
        "UPDATE plugin_file_buffers SET body=zeroblob(4) WHERE length(body)>0",
    ] {
        let transaction = runtime.transaction()?;
        transaction.execute(damage, [])?;
        assert_eq!(
            database::verify(&transaction, 3, &generation).err(),
            Some(BAD)
        );
    }
    runtime.execute("DELETE FROM plugin_file_uploads", [])?;
    assert!(
        !runtime
            .prepare("SELECT 1 FROM plugin_file_buffers")?
            .exists([])?
    );
    Ok(())
}
