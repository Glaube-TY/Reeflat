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
