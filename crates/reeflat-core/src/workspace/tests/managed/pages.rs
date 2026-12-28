use super::*;
#[test]
fn signed_pages_track_the_collection_and_reader() -> Result<()> {
    let (_dir, _proof, root) = create()?;
    let reader = session(&root)?;
    let insert = |key: &str, title: &str| {
        call(
            &reader,
            "data.create",
            json!({"requestId":id()?,"entityId":id()?,"typeKey":key,"values":{"title":title}}),
        )
    };
    for title in ["Alpha", "alpha", "Beta"] {
        insert("items", title)?;
    }
    let mut request = json!({"typeKey":"items","orderBy":"title","limit":1,"anyFilters":[[{"field":"title","op":"contains","value":"ALP"}],[{"field":"absent","op":"ne","value":null}]]});
    let first = call(&reader, "data.list", request.clone())?;
    assert_eq!(first["totalCount"], 2);
    assert_eq!(first["items"][0]["title"], "Alpha");
    let uncounted = reader.record_page(&encode(&request)?)?;
    assert_eq!(uncounted["items"], first["items"]);
    assert!(uncounted.get("totalCount").is_none());
    request["cursor"] = first["nextCursor"].clone();
    insert("elsewhere", "Unrelated")?;
    let second = call(&reader, "data.list", request.clone())?;
    assert_eq!(second["items"][0]["title"], "alpha");
    assert_eq!(second["nextCursor"], Value::Null);
    for (key, value) in [
        ("limit", json!(0)),
        ("descending", json!(true)),
        (
            "cursor",
            json!(format!("{}_", request["cursor"].as_str().unwrap())),
        ),
    ] {
        let mut altered = request.clone();
        altered[key] = value;
        assert!(call(&reader, "data.list", altered).is_err());
    }
    let other = root.record_session("notes", &id()?, true, false, &Plugin)?;
    assert!(call(&other, "data.list", request.clone()).is_err());
    insert("items", "Added")?;
    assert!(call(&reader, "data.list", request).is_err());
    Ok(())
}

#[test]
fn page_snapshot_releases_the_writer_and_checks_revocation() -> Result<()> {
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Reader<'a> {
        root: &'a Root,
        changed: AtomicBool,
        revoke: bool,
    }
    impl Authority for Reader<'_> {
        fn current(&self) -> bool {
            !self.revoke || !self.changed.load(Ordering::SeqCst)
        }
        fn field(&self, _: &str, _: &str, _: bool) -> bool {
            if !self.changed.swap(true, Ordering::SeqCst) {
                assert!(self.root.inner.try_lock().is_ok());
                call(&session(self.root).unwrap(),"data.create",json!({"requestId":id().unwrap(),"entityId":id().unwrap(),"typeKey":"items","values":{"title":"Concurrent"}})).unwrap();
            }
            true
        }
    }
    let (_dir, _proof, root) = create()?;
    call(
        &session(&root)?,
        "data.create",
        json!({"requestId":id()?,"entityId":id()?,"typeKey":"items","values":{"title":"Original"}}),
    )?;
    for revoke in [false, true] {
        let authority = Reader {
            root: &root,
            changed: AtomicBool::new(false),
            revoke,
        };
        let reader = root.record_session("notes", &id()?, true, false, &authority)?;
        let page = call(&reader, "data.list", json!({"typeKey":"items"}));
        if revoke {
            assert_eq!(page, Err(Error("forbidden")))
        } else {
            let page = page?;
            assert_eq!(page["totalCount"], 1);
            assert_eq!(page["items"][0]["title"], "Original");
        }
    }
    let stores = root.inner.lock().unwrap();
    assert_eq!(
        stores.db[1].query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row
            .get::<_, i64>(0))?,
        0
    );
    Ok(())
}

#[test]
fn previous_index_round_trip_with_old_proof_and_schema_one_backup() -> Result<()> {
    let (parent, secrets, root) = create()?;
    let path = parent.path().join("active");
    let g = root.generation();
    let entity = id()?;
    call(
        &session(&root)?,
        "data.create",
        json!({"typeKey":"items","requestId":id()?,"entityId":entity,"values":{"title":"retained"}}),
    )?;
    let members = root.inner.lock().unwrap().sources()?;
    assert!(prepare_previous_index(&path, &g, secrets.as_ref()).is_err());
    drop(root);
    let archive = parent.path().join("prior.reeflat-backup");
    prepare_previous_index(&path, &g, secrets.as_ref())?;
    println!("downgraded");
    fs::remove_file(path.join("reeflat.json"))?;
    let intent = Intent::Select {
        expected: &g.space_id,
        confirm: &|kind| kind == "restore_manifest",
    };
    recovery::recover_manifest(&path, &intent, secrets.as_ref())?;
    println!("proof recovered");
    let db = database::connections(&g.directory(&path), false)?;
    assert_eq!(
        canonical(&database::shape(&db[2])?)?.as_bytes(),
        include_bytes!("../../../../tests/workspace/index.json").as_slice()
    );
    let old: Value =
        serde_json::from_slice(include_bytes!("../../../../tests/workspace/index-all.json"))?;
    assert_eq!(
        json!(database::rows(
            &db[2],
            "SELECT type,name,tbl_name,sql FROM sqlite_master ORDER BY type,name"
        )?),
        old[0]
    );
    backup::Archive {
        path: &path,
        g: &g,
        db: &db,
        members,
    }
    .write(&archive, false, || {}, |_, m| Ok(m))?;
    println!("previous backup saved");
    drop(db);
    let target = parent.path().join("restored");

    restore_backup(&archive, &target, secrets.as_ref())?;
    println!("previous backup restored");
    for base in [&target, &path, &path] {
        println!("opening {:?}", base.file_name());
        let root = Root::open(
            base,
            Intent::Resume {
                expected: &g.space_id,
            },
            secrets.clone(),
        )?;
        database::verify(
            &database::read_role(base, &root.generation(), 2)?,
            2,
            &root.generation(),
        )?;
        let result = call(&session(&root)?, "data.list", json!({"typeKey":"items"}))?;
        assert_eq!(result["items"][0]["title"], "retained");
    }
    Ok(())
}
#[test]
fn unknown_and_misbound_previous_indexes_are_not_replaced() -> Result<()> {
    for change in [
        "CREATE TABLE unknown_shape(k TEXT)",
        "UPDATE index_metadata SET source_state_database_id='unrelated'",
        "UPDATE store_generation SET generation=generation+1",
    ] {
        let (parent, secrets, root) = create()?;
        let path = parent.path().join("active");
        let g = root.generation();
        drop(root);
        prepare_previous_index(&path, &g, secrets.as_ref())?;
        let dir = g.directory(&path);
        database::connect(&dir, 2, false)?.execute_batch(change)?;
        let index = dir.join("index.sqlite");
        let before = digest(fs::read(&index)?);
        assert!(
            Root::open(
                &path,
                Intent::Resume {
                    expected: &g.space_id
                },
                secrets.clone()
            )
            .is_err()
        );
        assert_eq!(digest(fs::read(index)?), before);
    }
    Ok(())
}
