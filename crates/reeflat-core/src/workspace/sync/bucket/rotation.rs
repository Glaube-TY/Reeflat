use super::*;
pub(super) const UNLOCK_REQUIRED: Error = Error("sync_password_updated");

impl Head {
    fn announcement(&self, revision: u64) -> Result<String> {
        Ok(digest(encode(&(
            "bucket-rotation-v1",
            &self.header,
            revision,
            digest(&self.control),
        ))?))
    }
    pub(super) fn check_rotation(
        &self,
        keys: &Keyring,
        account: &Account<'_>,
        mode: &Barrier,
        mark: &Mark,
    ) -> Result<()> {
        keys.matches(&account.account, mode)?;
        self.header.scope()?;
        require(
            self.header.slot == keys.header.slot && self.header.generation > keys.header.generation,
            STALE,
        )?;
        let packet = B64
            .decode(self.notice.as_deref().ok_or(DENY)?)
            .map_err(|_| DENY)?;
        let clear = keys
            .notice_key()?
            .open_frames(12, self.header.slot.as_bytes(), &packet)?;
        let (revision, seal): (u64, Seal) = serde_json::from_slice(&clear)?;
        require(
            revision > mark.revision && mode.term >= mark.term && mode.member_gen >= mark.members,
            STALE,
        )?;
        account.verify(
            &seal,
            mode,
            keys.space(),
            &self.announcement(revision)?,
            false,
        )?;
        Ok(())
    }
}
impl Keyring {
    pub(super) fn seal_head(
        &self,
        account: &Account<'_>,
        root: &Root,
        front: Front,
        seal: Seal,
    ) -> Result<Head> {
        let revision = front.revision;
        let signed = Signed { front, seal };
        let mut head = Head {
            header: self.header.clone(),
            control: self.control(&encode(&signed)?)?,
            notice: None,
        };
        if self.header.generation > 1 {
            let witness = account.witness(root, &signed.seal, &head.announcement(revision)?)?;
            head.notice = Some(B64.encode(self.notice_key()?.seal_frames(
                12,
                self.header.slot.as_bytes(),
                &encode(&(revision, witness))?,
            )?));
        }
        Ok(head)
    }
}
impl Root {
    fn accept_password(
        &self,
        bucket: &Bucket<'_>,
        account: &Account<'_>,
        old: &Value,
    ) -> Result<()> {
        let mut binding = self.binding_for(bucket, account)?;
        require(
            binding["slot"] == old["slot"]
                && binding["incarnation"] == old["incarnation"]
                && old["revoked"] != true,
            STALE,
        )?;
        binding["memberGeneration"] = old["memberGeneration"].clone();
        let mut stores = self.inner.lock().unwrap();
        stores.check()?;
        require(stores.db[0].execute("UPDATE app_settings SET value_json=? WHERE scope=? AND setting_key='bucket-binding' AND value_json=?",params![canonical(&binding)?,format!("device:{}",stores.g.device_id),canonical(old)?])?==1,CONFLICT)?;
        stores.refresh_publication()?;
        drop(stores);
        self.sync_settings_changed();
        Ok(())
    }
    pub(in crate::workspace) fn rotate_bucket(
        &self,
        account: &Account<'_>,
        password: &str,
        next: &str,
    ) -> Result<()> {
        let old = self.bucket_binding()?;
        let (endpoint, preview) = self.saved_bucket(account)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys: preview.keys,
            paused: None,
        };
        let mode = account.mode()?;
        let (mark, current) = bucket.pull(self, account, &mode)?;
        require(mark.ready && mark.handover.is_none(), STALE)?;
        let keys = bucket.keys.rotate(&endpoint, password, next)?;
        let updated = Bucket {
            endpoint: &endpoint,
            keys,
            paused: None,
        };
        let page = Page {
            index: None,
            snapshot: None,
            handover: None,
            previous: Some(Head::parse(&current.body)?),
            batches: vec![],
            files: vec![],
        };
        require(
            updated.publish(
                self,
                account,
                &mode,
                (&mark, Some(&current.tag)),
                page,
                true,
            )?,
            CONFLICT,
        )?;
        require(account.mode()? == mode, STALE)?;
        self.accept_password(&updated, account, &old)?;
        updated.pull(self, account, &mode).map(drop)
    }
    pub(in crate::workspace) fn unlock_bucket(
        &self,
        account: &Account<'_>,
        password: &str,
    ) -> Result<()> {
        let binding = self.bucket_binding()?;
        require(binding["reason"] == UNLOCK_REQUIRED.0, STALE)?;
        let (endpoint, prior) = self.local_bucket(account, &binding)?;
        let mode = account.mode()?;
        let current = endpoint.head()?.ok_or(STALE)?;
        let head = Head::parse(&current.body)?;
        head.check_rotation(&prior.keys, account, &mode, &self.bucket_mark(&prior.keys)?)?;
        let keys = head.header.open(password)?;
        let mut reader = keys.duplicate()?;
        reader.rewind(&endpoint, &prior.keys.header)?;
        require(
            *reader.unlock_material()? == *prior.keys.unlock_material()?,
            DENY,
        )?;
        head.verify(&keys, account, &mode, false, false)?;
        require(account.mode()? == mode, STALE)?;
        let bucket = Bucket {
            endpoint: &endpoint,
            keys,
            paused: None,
        };
        self.accept_password(&bucket, account, &binding)?;
        self.synchronize_bucket(account).map(drop)
    }
}
#[cfg(test)]
#[test]
fn history_remains_readable_after_two_rotations() -> Result<()> {
    let mode = Barrier {
        generation: id()?,
        baseline: digest("sample"),
        term: 1,
        member_gen: 1,
    };
    let provider = tests::local::Store::new()?;
    let endpoint = provider.endpoint()?;
    let initial = Keyring::create("initial password", "account", &id()?, &mode)?;
    let original = initial.control(b"first")?;
    assert!(matches!(
        initial.rotate(&endpoint, "wrong password", "third password"),
        Err(Error("sync_old_password_mismatch"))
    ));
    let second = initial.rotate(&endpoint, "initial password", "second password")?;
    let next = second.control(b"second")?;
    let third = second.rotate(&endpoint, "second password", "third password")?;
    assert!(third.header.open("second password").is_err());
    assert!(initial.read_control(&next).is_err());
    let mut reader = third.duplicate()?;
    reader.rewind(&endpoint, &second.header)?;
    assert_eq!(reader.read_control(&next)?, b"second");
    reader.rewind(&endpoint, &initial.header)?;
    assert_eq!(reader.read_control(&original)?, b"first");
    let page = third.history_page().ok_or(MISSING)?;
    let stored = endpoint.get(&page.key, MAX_PACKET)?.ok_or(MISSING)?;
    endpoint.put(&page.key, &stored.tag, b"torn")?;
    assert_eq!(
        third.duplicate()?.rewind(&endpoint, &initial.header),
        Err(INTEGRITY)
    );
    let torn = endpoint.get(&page.key, MAX_PACKET)?.ok_or(MISSING)?;
    endpoint.remove_block(&page.key, &torn.tag)?;
    assert_eq!(
        third.duplicate()?.rewind(&endpoint, &initial.header),
        Err(MISSING)
    );
    Ok(())
}
