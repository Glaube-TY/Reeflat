use super::*;

#[test]
fn quickjs_stream_and_domain() -> Result<()> {
    stream(5)
}
#[test]
#[ignore]
fn hundred_thousand_records() -> Result<()> {
    stream(3125)
}

fn stream(batches: usize) -> Result<()> {
    with_extensions(|host, api| {
        let source = r#"reeflat.registerOperation('begin',q=>reeflat.startRecordImport(q.jobId,'items',q.sourceHash));
reeflat.registerOperation('step',q=>reeflat.advanceRecordImport(q.jobId,q.offset,q.chunk,q.nextHash));
reeflat.registerOperation('inspect',q=>reeflat.recordImportStatus(q.jobId));
reeflat.registerOperation('resume',q=>reeflat.resumeRecordImport(q.jobId));
reeflat.registerOperation('count',q=>reeflat.aggregateRecords('items',{metrics:[{op:'count',as:'rows'}]}));
reeflat.registerOperation('find',q=>reeflat.searchRecords('items',q));
reeflat.registerOperation('hash',q=>reeflat.importChunkHash(q.chunk,q.nextHash));"#;
        let mut spec = manifest(
            "importer",
            source,
            &[
                ("begin", "write"),
                ("step", "write"),
                ("inspect", "read"),
                ("resume", "write"),
                ("count", "read"),
                ("find", "read"),
                ("hash", "read"),
            ],
        );
        spec["requiredFeatures"] = json!([
            "bulk-import@1",
            "record-indexes@1",
            "record-search@1",
            "record-aggregate@1",
            "dataset-query@1"
        ]);
        spec["storage"] = json!({"format":1,"types":[{"key":"items","idKey":"itemId","fields":{"title":{"type":"text","nullable":false,"minLength":1,"maxLength":64}}}]});
        spec["recordSearch"] = json!([{"collection":"items","fields":["title"]}]);
        spec["recordIndexes"] = json!([{"collection":"items","field":"title","direction":"asc"}]);
        spec["datasets"] = json!([{"version":1,"key":"books","collection":"items","fields":["title"],"aggregate":true}]);
        install(host, &spec, source, true);
        let monitor = r#"let revision=0;
reeflat.registerOperation('observe',async q=>{
 const {dataset}=(await reeflat.discoverDatasets()).items[0];
 if(q.begin){await reeflat.watchDomain(dataset.provider,e=>{revision=e.value.revision});return true;}
 if(q.list)return reeflat.listDataset(dataset,q.list);
 if(q.count)return reeflat.aggregateDataset(dataset,{metrics:[{op:'count',as:'rows'}]});
 return revision;
});"#;
        install(
            host,
            &manifest("monitor", monitor, &[("observe", "read")]),
            monitor,
            true,
        );
        let binding = host.binding("importer")?;
        assert!(!binding.builtin && !host.binding("monitor")?.builtin);
        let session = host.root.record_session(
            "importer",
            &binding.installation,
            true,
            true,
            binding.as_ref(),
        )?;
        let job = id()?;
        let count = batches * 32;
        let chunk = |batch: usize| -> Result<String> {
            let titles = (batch * 32..batch * 32 + 32)
                .map(|i| json!({"title":format!("潮汐{i}")}))
                .collect::<Vec<_>>();
            String::from_utf8(encode(&titles)?).map_err(|_| BAD)
        };
        let mut hashes = vec![String::new(); batches + 1];
        for i in (0..batches).rev() {
            hashes[i] = digest(format!("{}:{}", hashes[i + 1], chunk(i)?))
        }
        assert_eq!(
            call(
                api,
                "importer/hash",
                json!({"chunk":chunk(0)?,"nextHash":hashes[1]})
            ),
            hashes[0]
        );
        let watch = |v| call(api, "monitor/observe", v);
        assert_eq!(watch(json!({"begin":true})), true);
        let directory = {
            let stores = host.root.inner.lock().unwrap();
            stores.db[3].execute_batch("CREATE TEMP TABLE slot_meter(peak INTEGER);INSERT INTO slot_meter VALUES(0);CREATE TEMP TRIGGER count_slots AFTER INSERT ON plugin_data_write_intents BEGIN UPDATE slot_meter SET peak=max(peak,(SELECT count(*) FROM plugin_data_write_intents));END;")?;
            stores.g.directory(&stores.path)
        };
        let wal = || {
            ["core", "state", "index", "runtime"].map(|name| {
                directory
                    .join(format!("{name}.sqlite-wal"))
                    .metadata()
                    .map_or(0, |m| m.len())
            })
        };
        let before = wal();
        let revision = host.content_revision("importer");
        let first = call(
            api,
            "importer/begin",
            json!({"jobId":job,"sourceHash":hashes[0]}),
        );
        assert_eq!(first["offset"], 0);
        let start = Instant::now();
        let read_count = std::thread::scope(|scope| -> Result<usize> {
            let (sender, receiver) = std::sync::mpsc::channel::<String>();
            let session = &session;
            let reader = scope.spawn(move || -> Result<usize> {
                let target = receiver.recv().unwrap();
                let mut reads = 0;
                while receiver
                    .try_recv()
                    .is_err_and(|e| e == std::sync::mpsc::TryRecvError::Empty)
                {
                    let item = session.execute(
                        "data.get",
                        &encode(&json!({"typeKey":"items","entityId":target}))?,
                    )?;
                    assert!(string(&item, "title").starts_with("潮汐"));
                    reads += 1;
                    std::thread::sleep(Duration::from_millis(12));
                }
                Ok(reads)
            });
            for i in 0..batches {
                let progress = call(
                    api,
                    "importer/step",
                    json!({"jobId":job,"offset":i*32,"chunk":chunk(i)?,"nextHash":hashes[i+1]}),
                );
                assert_eq!(progress["offset"], (i + 1) * 32, "{progress}");
                assert_eq!(progress["batches"], i + 1);
                if i == 0 {
                    let page = watch(json!({"list":{"limit":1,"orderBy":"title"}}));
                    sender
                        .send(string(&page["items"][0], "itemId").to_owned())
                        .unwrap();
                }
                if i == 1 {
                    assert_eq!(
                        call(api, "importer/inspect", json!({"jobId":job})),
                        progress
                    );
                    assert_eq!(call(api, "importer/resume", json!({"jobId":job})), progress);
                }
                if (i + 1) % 250 == 0 {
                    println!(
                        "PROGRESS rows={} elapsed={:?}",
                        (i + 1) * 32,
                        start.elapsed()
                    )
                }
            }
            drop(sender);
            reader.join().unwrap()
        })?;
        let elapsed = start.elapsed();
        assert!(read_count > 0);
        let imported = wal();
        let status = call(api, "importer/inspect", json!({"jobId":job}));
        assert_eq!(status["state"], "completed");
        let (peak, slots): (i64, i64) = host.root.inner.lock().unwrap().db[3].query_row(
            "SELECT peak,(SELECT count(*) FROM plugin_data_write_intents) FROM slot_meter",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        assert_eq!((peak, slots), (1, 0));
        let frames = host.content_revision("importer") - revision;
        assert_eq!(frames, 1 + batches.div_ceil(128) as u64);
        for _ in 0..100 {
            if watch(json!({})) == revision + frames {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(watch(json!({})), revision + frames);
        assert_eq!(
            call(api, "importer/count", json!({}))["totals"]["rows"],
            count
        );
        assert_eq!(watch(json!({"count":true}))["matched"], count);
        let list = session.execute(
            "data.list",
            br#"{"typeKey":"items","limit":1,"orderBy":"title"}"#,
        )?;
        assert_eq!(list["totalCount"], count);
        let mut seen = BTreeSet::new();
        let mut query = json!({"query":"潮汐","limit":64});
        loop {
            let results = call(api, "importer/find", query.clone());
            for item in results["items"].as_array().unwrap() {
                assert!(seen.insert(string(item, "entityId").to_owned()));
            }
            if results["nextCursor"].is_null() {
                break;
            }
            query["cursor"] = results["nextCursor"].clone();
        }
        assert_eq!(seen.len(), count);
        let mut titles = BTreeSet::new();
        println!("SEARCH rows={} elapsed={:?}", seen.len(), start.elapsed());
        let mut list = json!({"limit":64,"orderBy":"title"});
        loop {
            let results = watch(json!({"list":list}));
            for item in results["items"].as_array().unwrap() {
                assert!(seen.remove(string(item, "itemId")));
                let number = string(item, "title")
                    .strip_prefix("潮汐")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap();
                assert!(number < count && titles.insert(number))
            }
            if results["nextCursor"].is_null() {
                break;
            }
            if titles.len() % 8000 == 0 {
                println!(
                    "DATASET rows={} elapsed={:?}",
                    titles.len(),
                    start.elapsed()
                )
            }
            list["cursor"] = results["nextCursor"].clone();
        }
        assert!(seen.is_empty());
        assert_eq!(titles.len(), count);
        println!(
            "BULK {}",
            json!({"rows":count,"batches":batches,"peak":peak,"slots":slots,"notifications":frames,"reader":read_count,"walBefore":before,"walAfterImport":imported,"walAfterRead":wal(),"writeMs":elapsed.as_millis() as u64,"totalMs":start.elapsed().as_millis() as u64,"unique":titles.len(),"aggregate":count,"search":count,"dataset":count})
        );
        Ok(())
    })
}
