use reeflat_contract::{Fault, sha256};
use reeflat_core::{
    Space,
    blob::{BLOCK, Blob, BlockRequest, LIMIT, Method, ObjectStore, Transfer},
    replication::{ColdPack, Publisher},
};
use std::{
    io::{self, Read},
    sync::{Arc, Barrier, Mutex},
    time::Duration,
};
use tempfile::tempdir;

#[test]
fn parallel_publish_shrinks_and_preserves_durable_order() {
    let folder = tempdir().unwrap();
    let mut source = Space::open(folder.path()).unwrap();
    let edits: Vec<_> = (0..48)
        .map(|n| {
            let mut op = source
                .edit("note", &n.to_string(), "title", None, Some(n.into()))
                .unwrap();
            op.op_id = format!("id-{}", 48 - n);
            op
        })
        .collect();
    let space = Arc::new(Mutex::new(source));
    let queue = Publisher::start(space.clone(), Duration::from_micros(500));
    let barrier = Arc::new(Barrier::new(edits.len()));
    let workers: Vec<_> = edits
        .iter()
        .cloned()
        .map(|op| {
            let queue = queue.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let (head, timing) = queue.submit(vec![op.clone()]).unwrap();
                (op.op_id, head.watermark, timing)
            })
        })
        .collect();
    let mut results: Vec<_> = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .collect();
    results.sort_by_key(|r| r.1);
    assert!(
        results
            .iter()
            .any(|(_, _, timing)| timing.count > 1 && timing.next_limit < timing.limit)
    );
    let head = space.lock().unwrap().head().unwrap();
    assert_eq!(head.watermark, 48);
    let segment = space.lock().unwrap().segment(head.clone(), 0).unwrap();
    let mut prior = 0;
    for (id, end, timing) in &results {
        assert!(timing.lock_us >= timing.fsync_us && timing.total_us >= timing.lock_us);
        let start = *end as usize - timing.count;
        assert!(
            segment.ops[start..*end as usize]
                .iter()
                .any(|op| &op.op_id == id)
        );
        if prior != *end {
            assert_eq!(prior as usize, start);
            println!("watermark={end} {timing:?}");
            prior = *end;
        }
    }
    assert_eq!(queue.submit(edits.clone()).unwrap().0, head);
    let mut bad = edits[0].clone();
    bad.value = 999.into();
    let mut extra = bad.clone();
    extra.op_id = "uncommitted".into();
    assert_eq!(queue.submit(vec![extra, bad]).unwrap_err(), Fault::Conflict);
    assert_eq!(space.lock().unwrap().head().unwrap(), head);
    drop(queue);
    while Arc::strong_count(&space) > 1 {
        std::thread::yield_now()
    }
    drop(space);
    let mut reopened = Space::open(folder.path()).unwrap();
    assert_eq!(reopened.outgoing().unwrap(), segment.ops);
}

#[test]
fn cold_publish_ignores_late_cancel_and_keeps_pending_edits() {
    let source = tempdir().unwrap();
    let destination = tempdir().unwrap();
    let mut hub = Space::open(source.path()).unwrap();
    let edits: Vec<_> = (0..130)
        .map(|n| {
            hub.edit("note", &n.to_string(), "title", None, Some(n.into()))
                .unwrap()
        })
        .collect();
    hub.merge_ops(&edits).unwrap();
    let head = hub.head().unwrap();
    let mut space = Space::open(destination.path()).unwrap();
    let old = space.manifest().clone();
    let mut pack = ColdPack::request(&space, head.clone()).unwrap();
    let mut broken = hub.segment(head.clone(), 0).unwrap();
    broken.ops[0].value = 999.into();
    assert_eq!(pack.push(&broken), Err(Fault::Integrity));
    assert_eq!(pack.publish(&mut space, || Ok(())), Err(Fault::Integrity));
    let load = |space: &Space| {
        let mut pack = ColdPack::request(space, head.clone()).unwrap();
        for offset in [0, 64, 128] {
            pack.push(&hub.segment(head.clone(), offset).unwrap())
                .unwrap()
        }
        pack
    };
    assert_eq!(
        load(&space).publish(&mut space, || Err(Fault::Busy)),
        Err(Fault::Busy)
    );
    assert_eq!(space.manifest(), &old);
    let pack = load(&space);
    let local = space
        .edit("note", "offline", "title", None, Some(3.into()))
        .unwrap();
    space.merge_ops(std::slice::from_ref(&local)).unwrap();
    let mut cancelled = false;
    pack.publish(&mut space, || {
        cancelled = true;
        Ok(())
    })
    .unwrap();
    assert!(cancelled);
    drop(space);
    let mut active = Space::open(destination.path()).unwrap();
    assert_ne!(active.manifest().active, old.active);
    assert_eq!(active.cursor(&head.peer).unwrap(), Some(130));
    assert_eq!(active.rows().unwrap().len(), 131);
    assert_eq!(active.outgoing().unwrap(), vec![local]);
    let followup = hub
        .edit("note", "1", "title", None, Some(55.into()))
        .unwrap();
    hub.merge_ops(&[followup]).unwrap();
    let page = hub.segment(hub.head().unwrap(), 130).unwrap();
    active.incremental(&page).unwrap();
    assert_eq!(active.incremental(&page), Err(Fault::Integrity));
    assert_eq!(active.cursor(&head.peer).unwrap(), Some(131));
}

#[test]
fn failed_candidate_does_not_publish_a_partial_prefix() {
    let source = tempdir().unwrap();
    let destination = tempdir().unwrap();
    let mut hub = Space::open(source.path()).unwrap();
    let edits: Vec<_> = (0..65)
        .map(|n| {
            hub.edit("note", &n.to_string(), "title", None, Some(n.into()))
                .unwrap()
        })
        .collect();
    hub.merge_ops(&edits).unwrap();
    let head = hub.head().unwrap();
    let mut space = Space::open(destination.path()).unwrap();
    let active = space.manifest().clone();
    let mut collision = edits[64].clone();
    collision.value = 999.into();
    space.merge_ops(std::slice::from_ref(&collision)).unwrap();
    let mut pack = ColdPack::request(&space, head.clone()).unwrap();
    for offset in [0, 64] {
        pack.push(&hub.segment(head.clone(), offset).unwrap())
            .unwrap()
    }
    assert_eq!(pack.publish(&mut space, || Ok(())), Err(Fault::Conflict));
    drop(space);
    let reopened = Space::open(destination.path()).unwrap();
    assert_eq!(reopened.manifest(), &active);
    assert_eq!(reopened.rows().unwrap(), vec![collision]);
    assert_eq!(reopened.cursor(&head.peer).unwrap(), None);
}

#[test]
fn streaming_limit_resume_and_deduplication() {
    let source = tempdir().unwrap();
    let destination = tempdir().unwrap();
    let sender = Space::open(source.path()).unwrap().objects().unwrap();
    let receiver = Space::open(destination.path()).unwrap().objects().unwrap();
    let blob = sender.import(io::repeat(42).take(LIMIT)).unwrap();
    assert_eq!(blob.size, LIMIT);
    assert_eq!(
        sender.import(io::repeat(42).take(LIMIT + 1)),
        Err(Fault::Invalid)
    );
    for offset in (0..LIMIT).step_by(BLOCK) {
        let bytes = sender.block(&blob, offset).unwrap();
        let digest = sha256(bytes.as_slice()).unwrap();
        if offset == 0 {
            assert_eq!(
                receiver.append(&blob, 1, &bytes, &digest),
                Err(Fault::Invalid)
            );
            assert_eq!(
                receiver.append(&blob, offset, &bytes, "wrong"),
                Err(Fault::Integrity)
            );
        }
        assert_eq!(receiver.offset(&blob).unwrap(), offset);
        let end = receiver.append(&blob, offset, &bytes, &digest).unwrap();
        if offset == BLOCK as u64 {
            let resumed = Space::open(destination.path()).unwrap().objects().unwrap();
            assert_eq!(resumed.offset(&blob).unwrap(), end);
            assert_eq!(resumed.append(&blob, offset, &bytes, &digest).unwrap(), end);
        }
    }
    assert_eq!(receiver.offset(&blob).unwrap(), LIMIT);
    assert_eq!(receiver.block(&blob, 0).unwrap(), vec![42; BLOCK]);
    let wrong = Blob {
        digest: "a".repeat(64),
        size: 1,
    };
    assert_eq!(
        receiver.append(&wrong, 0, b"a", &sha256(&b"a"[..]).unwrap()),
        Err(Fault::Integrity)
    );
    assert_eq!(receiver.offset(&wrong).unwrap(), 0);
}

#[test]
fn local_and_presigned_s3_bind_method_object_offset_and_expiry() {
    struct MockS3(u64, bool);
    impl ObjectStore for MockS3 {
        fn grant(&self, request: &BlockRequest, _: u64) -> Result<Transfer, Fault> {
            let mut grant = request.clone();
            if self.1 {
                grant.offset += 1
            }
            Ok(Transfer::Presigned {
                request: grant,
                url: format!(
                    "https://bucket.example/objects/{}/{}?signed=test",
                    request.blob.digest, request.offset
                ),
                expires_ms: self.0,
            })
        }
    }
    let folder = tempdir().unwrap();
    let objects = Space::open(folder.path()).unwrap().objects().unwrap();
    let blob = objects.import(&b"test"[..]).unwrap();
    for method in [
        Method::Get,
        Method::Put {
            checksum: blob.digest.clone(),
        },
    ] {
        let request = BlockRequest {
            blob: blob.clone(),
            offset: 0,
            method,
        };
        assert!(matches!(
            request.transfer(&objects, 1),
            Ok(Transfer::Direct)
        ));
        let grant = request.transfer(&MockS3(100, false), 1).unwrap();
        assert!(matches!(grant,Transfer::Presigned{request:ref granted,..} if granted==&request));
        for mock in [
            MockS3(1, false),
            MockS3(100, true),
            MockS3(1_000_000, false),
        ] {
            assert!(request.transfer(&mock, 1).is_err())
        }
    }
}
