use super::*;
impl Session<'_> {
    pub(super) fn asset(&self, s: &Stores, v: &Value, write: bool) -> Result<Value> {
        let offset = number(v, "offset");
        if !write {
            let (hash,size):(String,i64)=s.db[1].query_row("SELECT o.sha256,o.bytes FROM sparse_assets a JOIN sparse_attachments b USING(version_id) JOIN sparse_objects o USING(object_id) JOIN sparse_records r ON r.entity_id=a.entity WHERE a.entity=? AND a.version_id=? AND r.collection=? AND r.deleted=0 AND b.deleted=0",params![string(v,"attachmentId"),string(v,"versionId"),collection(&self.module,ASSETS)],|r|Ok((r.get(0)?,r.get(1)?))).optional()?.ok_or(MISS)?;
            require(offset <= size && valid_digest(&hash), ARG)?;
            let path = s.path.join("files/.platform/attachments").join(&hash);
            let mut input = open_file(&path)?;
            require(
                input.metadata()?.len() == size as u64
                    && reeflat_contract::sha256(&mut input).map_err(|_| BAD)? == hash,
                BAD,
            )?;
            std::io::Seek::seek(&mut input, std::io::SeekFrom::Start(offset as u64))?;
            let mut chunk = vec![0; FRAME.min((size - offset) as usize)];
            input.read_exact(&mut chunk)?;
            return Ok(
                json!({"contentBase64":STANDARD.encode(chunk),"offset":offset,"totalBytes":size,"sha256":hash}),
            );
        }
        let m: Manifest = serde_json::from_value(v["manifest"].clone()).map_err(|_| ARG)?;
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
        ticket.as_object_mut().ok_or(ARG)?.remove("contentBase64");
        let key = hash(&(&self.module, &self.installation, ticket))?;
        let t = Transaction {
            request: request.into(),
            author: self.installation.clone(),
            dataset: source(&self.module),
            ..Default::default()
        };
        let slot = Upload {
            base: &s.path,
            runtime: &s.db[3],
            t: &t,
            m: &m,
            key: &key,
            prefixes: Some(&self.prefixes),
        };
        let Some(encoded) = v["contentBase64"].as_str() else {
            let received:i64=s.db[3].query_row("SELECT received FROM sparse_uploads WHERE request=? AND subject=? AND dataset=? AND stage=?",params![format!("{request}/{}",m.object_id),t.author,t.dataset,format!("files/.platform/attachment-staging/{}",digest(format!("{key}{}",m.object_id)))],|r|r.get(0)).optional()?.unwrap_or(0);
            return Ok(json!({"received":received,"complete":false}));
        };
        let bytes = decode_frame(encoded).map_err(|_| ARG)?;
        require(offset + bytes.len() as i64 <= m.bytes, ARG)?;
        let received = slot.append(offset, bytes.as_slice(), || self.authority.current())?;
        if received < m.bytes {
            return Ok(json!({"received":received,"complete":false}));
        }
        let cmd = json!({"operation":if rev==0{"create"}else{"update"},"typeKey":ASSETS,"entityId":m.attachment_id,"expectedRevision":rev,"replace":rev>0,"values":{"name":name,"mime":mime,"manifest":m,"predecessor":prior}});
        let ack = self.commit_records(s, request, cmd, true)?;
        Ok(json!({"received":received,"complete":true,"receipt":ack}))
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
