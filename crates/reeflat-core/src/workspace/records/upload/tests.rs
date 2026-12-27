use super::*;

struct Approved;
impl Authority for Approved {
    fn current(&self) -> bool {
        true
    }
}

fn asset(content: &[u8]) -> Result<Value> {
    Ok(
        json!({"requestId":id()?,"expectedRevision":0,"manifest":{"attachmentId":id()?,"versionId":id()?,"objectId":id()?,"sha256":digest(content),"layout":"whole","bytes":content.len().to_string()},"offset":"0","name":"example.txt","mime":"text/plain","contentBase64":STANDARD.encode(content)}),
    )
}

fn write(
    root: &Root,
    installation: &str,
    command: &Value,
    interrupt: Option<&'static str>,
) -> Result<Value> {
    let mut session = root.record_session("notes", installation, true, true, &Approved)?;
    session.interrupt = interrupt;
    session.execute("data.attachment.write", &encode(command)?)
}

#[test]
fn sparse_probe_resumes_after_bytes_or_business_commit() -> Result<()> {
    for step in ["renamed", "uploaded", "intent", "committed", "projected"] {
        let (parent, secrets, root) = crate::workspace::tests::create()?;
        let installation = id()?;
        let mut command = asset(b"stream")?;
        assert_eq!(
            write(
                &root,
                &installation,
                &command,
                Some(if step == "renamed" { "uploaded" } else { step })
            ),
            Err(UNKNOWN)
        );
        if step == "renamed" {
            root.inner.lock().unwrap().db[3].execute(
                "UPDATE sparse_uploads SET received=0,prefix_hash=?",
                [digest([])],
            )?;
        }
        let path = parent.path().join("active");
        drop(root);
        let root = Root::open(&path, Intent::Resume { expected: "" }, secrets)?;
        let committed = matches!(step, "committed" | "projected");
        {
            let stores = root.inner.lock().unwrap();
            stores.settle_sparse_uploads()?;
            assert_eq!(
                stores.db[3].query_row("SELECT count(*) FROM sparse_uploads", [], |row| row
                    .get::<_, i64>(0))?,
                i64::from(!committed)
            );
            assert!(
                !stores.db[3]
                    .prepare("SELECT 1 FROM plugin_data_write_intents WHERE outcome='unknown'")?
                    .exists([])?
            );
        }
        assert_eq!(
            fs::read(
                path.join("files/.platform/attachments")
                    .join(digest(b"stream"))
            )?,
            b"stream"
        );
        command["offset"] = json!("6");
        command.as_object_mut().unwrap().remove("contentBase64");
        let mut changed = command.clone();
        changed["name"] = json!("wrong.txt");
        assert!(write(&root, &installation, &changed, None).is_err());
        let result = write(&root, &installation, &command, None)?;
        assert_eq!(result["complete"], true);
        assert_eq!(result["received"], "6");
        assert_eq!(write(&root, &installation, &command, None)?, result);
        let stores = root.inner.lock().unwrap();
        assert!(
            !stores.db[3]
                .prepare("SELECT 1 FROM sparse_uploads")?
                .exists([])?
        );
        assert_eq!(
            stores.db[1].query_row(
                "SELECT count(*) FROM local_commits WHERE request_id=?",
                [command["requestId"].as_str().unwrap()],
                |row| row.get::<_, i64>(0)
            )?,
            1
        );
    }
    Ok(())
}

#[test]
fn placement_change_invalidates_verified_read_and_staged_prefix() -> Result<()> {
    let (parent, _proof, root) = crate::workspace::tests::create()?;
    let installation = id()?;
    let mut command = asset(b"stream")?;
    command["contentBase64"] = json!(STANDARD.encode(b"str"));
    assert_eq!(
        write(&root, &installation, &command, None)?["received"],
        "3"
    );
    let folder = parent.path().join("active/files/.platform");
    let path = entries(&folder.join("attachment-staging"))?.remove(0);
    let displaced = folder.join("old");
    fs::rename(&path, &displaced)?;
    fs::write(&path, b"bad")?;
    command["contentBase64"] = json!(STANDARD.encode(b"eam"));
    command["offset"] = json!("3");
    assert!(write(&root, &installation, &command, None).is_err());
    fs::remove_file(&path)?;
    fs::rename(&displaced, &path)?;
    assert_eq!(
        write(&root, &installation, &command, None)?["complete"],
        true
    );
    let read = |offset: &str| {
        root.record_session("notes",&installation,true,true,&Approved)?.execute("data.attachment.read",
        &encode(&json!({"attachmentId":command["manifest"]["attachmentId"],"versionId":command["manifest"]["versionId"],"offset":offset}))?)
    };
    assert_eq!(read("0")?["contentBase64"], STANDARD.encode(b"stream"));
    assert_eq!(read("3")?["contentBase64"], STANDARD.encode(b"eam"));
    assert_eq!(root.sparse_cache.lock().unwrap().verified.len(), 1);
    let target = folder.join("attachments").join(digest(b"stream"));
    fs::rename(&target, displaced)?;
    fs::write(&target, b"broken")?;
    assert!(read("3").is_err());
    Ok(())
}
