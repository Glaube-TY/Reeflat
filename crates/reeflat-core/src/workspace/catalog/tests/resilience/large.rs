use super::*;
const KEY: &str = "tide-atlas";
fn location() -> PathBuf {
    PathBuf::from(std::env::var_os("REEFLAT_AUTHOR_MARKET").unwrap())
}
fn inspect(h: &Arc<Host>, path: &Path) -> Result<Value> {
    let file = open_file(path)?;
    let upload = h.stage_extension("", Some(file.metadata()?.len()), file)?;
    let result = h.manage(&Context::default(), "platform.plugins.inspect", &upload)?;
    assert!(
        h.manage(&Context::default(), "platform.plugins.inspect", &upload)
            .is_err()
    );
    Ok(result)
}
fn install_file(h: &Arc<Host>, path: &Path) -> Result<Value> {
    let plan = inspect(h, path)?;
    let input = json!({"key":plan["key"],"context":h.context,"ticket":plan["ticket"],"expectedRevision":plan["expectedRevision"],"enable":true});
    let op = "platform.plugins.install";
    let result = h.manage(&Context::default(), op, &input);
    assert!(h.manage(&Context::default(), op, &input).is_err());
    result
}
impl Host {
    pub(in crate::workspace) fn load_archive_fixture(
        self: &Arc<Self>,
        name: &str,
    ) -> Result<String> {
        self.trust_fixture();
        let record = install_file(self, &location().join(name))?;
        Ok(string(&record, "digest").to_owned())
    }
    pub(in crate::workspace) fn active_archive_digest(&self) -> Option<String> {
        self.binding(KEY).ok().map(|b| b.package.digest.clone())
    }
}
fn record_sizes(h: &Host, key: &str) -> Result<(u64, u64)> {
    let s = h.platform_files()?;
    let (_, _, raw) = s
        .extension_file(&format!("extensions/{key}/selection.json"), None)?
        .unwrap();
    let v = wire::decode_value(&raw).unwrap();
    let chunks = h.binding(key)?.package.len().div_ceil(1 << 20);
    let pages = v["pages"].as_u64().unwrap_or_default();
    if chunks > 16 {
        assert_eq!(v["format"], "extension-pages-v1");
        assert_eq!(pages, chunks.div_ceil(16));
        assert!(raw.len() < 1024);
    } else {
        assert_eq!(array(&v, "chunks").len() as u64, chunks);
    }
    Ok((chunks, pages))
}

#[test]
#[ignore = "requires offline author samples"]
fn large_parts_resume() -> Result<()> {
    with_extensions(|host, api| {
        let digest = host.load_archive_fixture("1.0.0.zip")?;
        let old = host.previous(KEY).unwrap();
        let package = Package::open(&location().join("1.0.1.zip"), false)?;
        host.publish(&package, true, true, Some(&old), None)?;
        let folder = format!("extensions/{KEY}/{}", package.digest());
        let files = host.platform_files()?;
        let pending = || {
            call(api, "platform.plugins.sync-status", json!({}))["pendingSelections"][KEY].clone()
        };
        let path = format!("{folder}/page-1.json");
        let (page_id, page_rev, page) = files.extension_file(&path, None)?.unwrap();
        let (_, _, other) = files
            .extension_file(&format!("{folder}/page-0.json"), None)?
            .unwrap();
        files.extension_file(&path, Some((&other, page_rev)))?;
        host.shared_applied()?;
        assert_eq!(host.active_archive_digest(), Some(digest.clone()));
        assert_eq!(pending(), CHANGED.0);
        files.extension_file(&path, Some((&page, page_rev + 1)))?;
        let (part, revision, mut original) = files
            .extension_file(&format!("{folder}/17.bin"), None)?
            .unwrap();
        original[0] ^= 1;
        files.extension_file(&format!("{folder}/17.bin"), Some((&original, revision)))?;
        host.reconcile_changes(BTreeSet::from([page_id]))?;
        assert_eq!(pending(), CHANGED.0);
        assert_eq!(host.active_archive_digest(), Some(digest.clone()));
        original[0] ^= 1;
        files.extension_file(&format!("{folder}/17.bin"), Some((&original, revision + 1)))?;
        let (last_id, _, _) = files
            .extension_file(&format!("{folder}/32.bin"), None)?
            .unwrap();
        let hide = |deleted: Option<i64>| {
            let root = host.root.inner.lock().unwrap();
            assert_eq!(
                root.db[1]
                    .execute(
                        "UPDATE managed_files SET deleted_at=? WHERE file_id=?",
                        params![deleted, last_id]
                    )
                    .unwrap(),
                1
            );
        };
        hide(Some(now()));
        host.reconcile_changes(BTreeSet::from([part]))?;
        assert_eq!(pending(), "extension_parts_pending");
        assert_eq!(host.active_archive_digest(), Some(digest));
        assert_eq!(host.partial_size(KEY), Some(32 << 20));
        hide(None);
        host.reconcile_changes(BTreeSet::from([last_id]))?;
        assert!(pending().is_null());
        assert!(host.partial_size(KEY).is_none());
        assert_eq!(
            host.active_archive_digest().as_deref(),
            Some(package.digest())
        );
        println!(
            "RESUME {}",
            json!({"reorderedPage":"rejected","changedBytes":"rejected","missing":32,"saved":32<<20,"oldActive":true,"generationRestart":false,"sha256":package.digest()})
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires offline author samples"]
fn large_author_packages() -> Result<()> {
    let base = location();
    let matrix: Value = serde_json::from_reader(open_file(&base.join("result.json"))?)?;
    hardening::reopen_after(
        |h| {
            for entry in array(&matrix, "packages") {
                let start = package::counts();
                let installed = install_file(h, &base.join(string(entry, "file")))?;
                assert_eq!(installed["digest"], entry["sha256"]);
                let (chunks, pages) = record_sizes(h, KEY)?;
                let counts = package::counts();
                assert_eq!((counts.0 - start.0, counts.1 - start.1), (1, 1));
                let response = call(&h.api(), "tide-atlas/summary", json!({}));
                assert_eq!(response["totalBytes"], entry["resource"]);
                assert_eq!(
                    STANDARD.decode(string(&response, "base64")).unwrap().len(),
                    13
                );
                let binding = h.binding(KEY)?;
                let scoped = h.scoped(actor(&binding));
                let offset = entry["resource"].as_u64().unwrap() - 13;
                let tail = call(
                    &scoped,
                    "package.resources.read",
                    json!({"key":"atlas","offset":offset,"length":512}),
                );
                assert_eq!(tail["totalBytes"], entry["resource"]);
                assert_eq!(STANDARD.decode(string(&tail, "base64")).unwrap().len(), 13);
                for key in ["main.js", "../atlas", "absent"] {
                    let denied = scoped.invoke(
                        &Context::default(),
                        "package.resources.read",
                        Some(&raw(&json!({"key":key,"offset":0,"length":1}))?),
                    );
                    assert!(denied.error.is_some());
                }
                let icon = json!({"context":h.context,"key":KEY,"installationId":installed["installationId"],"installationRevision":installed["revision"],"path":installed["descriptor"]["appIcon"]});
                for _ in 0..8 {
                    let result = h.capability(
                        &Context::default(),
                        "platform.plugins.resources.read",
                        &icon,
                    )?;
                    assert_eq!(
                        result["sha256"],
                        digest(STANDARD.decode(string(&result, "base64")).unwrap())
                    );
                }
                assert_eq!(package::counts(), counts);
                println!(
                    "PRIVATE {}",
                    json!({"version":entry["version"],"bytes":entry["bytes"],"sha256":installed["digest"],"chunks":chunks,"pages":pages,"expansions":counts.1-start.1,"icons":8,"reopened":package::counts().0-counts.0,"reexpanded":package::counts().1-counts.1,"tailBytes":13})
                );
            }
            let before = h.previous(KEY).unwrap();
            for entry in array(&matrix, "rejections") {
                let error = install_file(h, &base.join(string(entry, "file"))).unwrap_err();
                assert_eq!(error.0, string(entry, "local"));
                assert_eq!(h.previous(KEY).as_ref(), Some(&before));
                assert!(h.binding(KEY).is_ok());
                println!(
                    "VERIFIER_MATCH {}",
                    json!({"file":entry["file"],"code":error.0})
                );
            }
            Ok(())
        },
        |h| {
            let p = h.binding(KEY)?;
            assert!(p.package.len() > 64 << 20);
            assert_eq!(p.package.digest, matrix["packages"][3]["sha256"]);
            let old = h.scoped(actor(&p));
            let inspected = inspect(h, &base.join("1.0.3.zip"))?;
            toggle(h, KEY, false);
            let stale = old.invoke(
                &Context::default(),
                "package.resources.read",
                Some(&raw(&json!({"key":"atlas","offset":0,"length":1}))?),
            );
            assert!(stale.error.is_some());
            let input = json!({"ticket":inspected["ticket"],"context":h.context,"key":KEY,"expectedRevision":inspected["expectedRevision"]});
            assert_eq!(
                h.manage(&Context::default(), "platform.plugins.install", &input),
                Err(CONFLICT)
            );
            let path = h
                .root
                .inner
                .lock()
                .unwrap()
                .path
                .join("plugins")
                .join(KEY)
                .join(format!("{}.zip", p.package.digest));
            assert!(path.is_file());
            uninstall(h, KEY);
            assert!(!path.exists() && h.binding(KEY).is_err());
            println!("REOPEN local=true oldTicket=false staleBinding=false removed=true");
            Ok(())
        },
    )?;
    with_extensions(|h, _| {
        let installed = install_file(h, &base.join("theme.zip"))?;
        let key = string(&installed["descriptor"], "key");
        let before = package::counts();
        let appearance = &installed["descriptor"]["appearance"];
        let mut hits = 0;
        for (icon, path) in appearance["icons"].as_object().unwrap() {
            if !matches!(path.as_str(), Some("coast.png" | "shore.png")) {
                continue;
            }
            let req = json!({"context":h.context,"key":key,"installationId":installed["installationId"],"installationRevision":installed["revision"],"icon":icon,"offset":1<<20,"length":16384});
            let piece =
                h.capability(&Context::default(), "platform.plugins.resources.read", &req)?;
            assert_eq!(piece["sha256"], matrix["theme"]["pngSha256"]);
            assert_eq!(piece["totalBytes"], matrix["theme"]["uniquePngBytes"]);
            assert_eq!(
                STANDARD.decode(string(&piece, "base64")).unwrap().len(),
                16384
            );
            hits += 1;
        }
        assert_eq!(hits, 8);
        assert_eq!(before, package::counts());
        println!(
            "THEME_READ {}",
            json!({"icons":hits,"uniqueBytes":matrix["theme"]["uniquePngBytes"],"archiveReads":package::counts().0-before.0,"expansions":package::counts().1-before.1})
        );
        uninstall(h, key);
        for entry in array(&matrix, "compressed") {
            let record = install_file(h, &base.join(string(entry, "file")))?;
            assert_eq!(record["digest"], entry["sha256"]);
            let package = h.binding(KEY)?.package.clone();
            assert_eq!(
                package.resource_size("atlas.bin")?,
                entry["resourceBytes"].as_u64().unwrap()
            );
            assert_eq!(
                package
                    .resource_range("atlas.bin", package.resource_size("atlas.bin")? - 16, 16)?
                    .len(),
                16
            );
            println!("EXPANDED {}", entry);
        }
        uninstall(h, KEY);
        Ok(())
    })
}
