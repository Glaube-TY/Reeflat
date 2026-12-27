use super::*;
impl Session<'_> {
    pub(in crate::workspace::records::session) fn asset(
        &self,
        v: &Value,
        write: bool,
    ) -> Result<Value> {
        let offset = attachment_length(&v["offset"])?;
        let decimal = v["offset"].is_string() || v["manifest"]["bytes"].is_string();
        let length = |size: i64| {
            if decimal || size > 9_007_199_254_740_991 {
                json!(size.to_string())
            } else {
                json!(size)
            }
        };
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        self.check(write)?;
        let generation = stores.g.clone();
        let base = stores.path.clone();
        if !write {
            let lookup = |s: &Stores| -> Result<(String, i64)> {
                s.db[1].query_row("SELECT o.sha256,o.bytes FROM sparse_assets a JOIN sparse_attachments b USING(version_id) JOIN sparse_objects o USING(object_id) JOIN sparse_records r ON r.entity_id=a.entity WHERE a.entity=? AND a.version_id=? AND r.collection=? AND r.deleted=0 AND b.deleted=0",params![string(v,"attachmentId"),string(v,"versionId"),collection(&self.module,ASSETS)],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(MISS)
            };
            let (hash, size) = lookup(&stores)?;
            require(offset <= size && valid_digest(&hash), ARG)?;
            drop(stores);
            let path = base.join("files/.platform/attachments").join(&hash);
            let mut object = self.root.sparse_object(path, &hash, size as u64)?;
            let chunk = object.frame(offset as u64)?;
            let stores = self.root.inner.lock().unwrap();
            stores.check()?;
            require(
                stores.g == generation && lookup(&stores)? == (hash.clone(), size),
                CHANGED,
            )?;
            self.check(false)?;
            return Ok(
                json!({"contentBase64":STANDARD.encode(chunk),"offset":length(offset),"totalBytes":length(size),"sha256":hash}),
            );
        }
        let mut manifest = v["manifest"].clone();
        let size = attachment_length(&manifest["bytes"])?;
        manifest["bytes"] = json!(size);
        let m: Manifest = serde_json::from_value(manifest).map_err(|_| ARG)?;
        let name = string(v, "name");
        let mime = string(v, "mime");
        let prior = string(v, "predecessor");
        let rev = number(v, "expectedRevision");
        require(
            m.validate().is_ok()
                && m.bytes > 0
                && !name.is_empty()
                && name.len() <= 255
                && mime.len() <= 128
                && ![name, mime].iter().any(|k| k.contains(['\0', '\r', '\n']))
                && prior != m.version_id
                && (rev == 0) == prior.is_empty()
                && offset <= m.bytes,
            ARG,
        )?;
        let request = string(v, "requestId");
        let mut ticket = v.clone();
        ticket["offset"] = json!(0);
        ticket["manifest"]["bytes"] = json!(size);
        ticket.as_object_mut().ok_or(ARG)?.remove("contentBase64");
        let key = hash(&(&self.module, &self.installation, ticket))?;
        let t = Transaction {
            request: request.into(),
            author: self.installation.clone(),
            dataset: source(&self.module),
            ..Default::default()
        };
        let slot = Upload {
            root: self.root,
            base: &base,
            generation: &generation,
            t: &t,
            m: &m,
            key: &key,
            frame: FRAME,
        };
        let mut command = json!({"operation":if rev==0{"create"}else{"update"},"typeKey":ASSETS,"entityId":m.attachment_id,"expectedRevision":rev,"replace":rev>0,"values":{"name":name,"mime":mime,"manifest":m,"predecessor":prior}});
        let bytes = if let Some(encoded) = v["contentBase64"].as_str() {
            let frame = decode_frame(encoded).map_err(|_| ARG)?;
            require(frame.len() as i64 <= m.bytes - offset, ARG)?;
            frame
        } else {
            self.validate_mutation(&mut command, false, true)?;
            let fingerprint =
                database::fingerprint(&self.installation, &self.module, &canonical(&command)?)?;
            if let Some(proof) = receipt(
                &stores.db[1],
                &generation.device_id,
                request,
                &self.module,
                &fingerprint,
            )? {
                let ack = response(&stores.db[1], &self.module, &command, &proof)?;
                upload::finish(&stores.db[3], request, &m)?;
                return Ok(json!({"received":length(size),"complete":true,"receipt":ack}));
            }
            let received = slot.progress(&stores.db[3])?;
            if received.is_none()
                || received != Some(size)
                    && !present(&base.join("files/.platform/attachments").join(&m.sha256))?
            {
                return Ok(
                    json!({"received":length(received.unwrap_or_default()),"complete":false}),
                );
            }
            Vec::new()
        };
        drop(stores);
        let received = slot.append(offset, bytes.as_slice(), || self.authority.current())?;
        if received < size {
            return Ok(json!({"received":length(received),"complete":false}));
        }
        self.checkpoint("uploaded")?;
        let mut stores = self.root.record_writer();
        stores.check()?;
        require(stores.g == generation, CHANGED)?;
        self.check(true)?;
        let result = self.commit_records(&stores, request, command, true);
        stores.changed();
        let ack = result?;
        upload::finish(&stores.db[3], request, &m)?;
        self.check(true).map_err(|_| UNKNOWN)?;
        Ok(json!({"received":length(received),"complete":true,"receipt":ack}))
    }
    pub(super) fn persist_asset(
        module: &str,
        db: &Connection,
        values: &Value,
        replace: bool,
    ) -> Result<()> {
        let m: Manifest = serde_json::from_value(values["manifest"].clone())?;
        require(m.validate().is_ok() && m.bytes > 0, ARG)?;
        let prior = string(values, "predecessor");
        if replace {
            require(db.prepare("SELECT 1 FROM sparse_attachments a WHERE attachment=? AND version_id=? AND NOT EXISTS(SELECT 1 FROM sparse_attachments b WHERE b.predecessor=a.version_id)")?.exists(params![m.attachment_id,prior])?,CONFLICT)?
        }
        for (uuid, kind) in [
            (&m.version_id, Class::Version),
            (&m.object_id, Class::Object),
        ] {
            require(
                db.execute(
                    "INSERT OR IGNORE INTO sparse_ids VALUES(?,?,?,?,?)",
                    params![
                        uuid,
                        serde_json::to_value(kind)?.as_str(),
                        source(module),
                        m.attachment_id,
                        m.version_id
                    ],
                )? == 1,
                CONFLICT,
            )?
        }
        db.execute(
            "INSERT INTO sparse_objects VALUES(?,?,?,?)",
            params![m.object_id, m.sha256, m.bytes, m.layout],
        )?;
        db.execute(
            "INSERT INTO sparse_attachments VALUES(?,?,?,NULLIF(?,''),?,?,0)",
            params![
                m.version_id,
                m.attachment_id,
                m.object_id,
                prior,
                string(values, "name"),
                string(values, "mime")
            ],
        )?;
        db.execute(
            "INSERT INTO sparse_assets VALUES(?,?,?)",
            params![
                m.attachment_id,
                field(module, ASSETS, "manifest"),
                m.version_id
            ],
        )?;
        Ok(())
    }
}
