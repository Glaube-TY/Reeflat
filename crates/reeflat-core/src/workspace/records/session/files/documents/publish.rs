use super::*;

struct Destination {
    path: PathBuf,
    pin: Pin,
    prior: Option<String>,
    matches: bool,
}
impl Destination {
    fn prepare(path: PathBuf, c: &Control, prior: Option<&Control>) -> Result<Self> {
        let parent = path.parent().ok_or(UNSAFE)?;
        backup::ensure_dir(parent)?;
        let pin = Pin::new(parent)?;
        let mut matches = false;
        let prior = if present(&path)? {
            let key = pin.placement_key(&path)?;
            let (size, hash) = recovery::hash_file(&path)?;
            matches = size == c.size && hash == c.content_hash;
            require(
                (matches || prior.is_some_and(|p| size == p.size && hash == p.content_hash))
                    && pin.placement_key(&path)? == key,
                EXTERNAL,
            )?;
            Some(key)
        } else {
            None
        };
        Ok(Self {
            path,
            pin,
            prior,
            matches,
        })
    }
    fn verify(&self) -> Result<()> {
        self.pin.verify()?;
        require(
            if let Some(key) = &self.prior {
                self.pin.placement_key(&self.path)? == *key
            } else {
                !present(&self.path)?
            },
            EXTERNAL,
        )
    }
    fn install(&self, output: &Path, deleted: bool) -> Result<()> {
        self.verify()?;
        if deleted {
            if self.prior.is_some() {
                fs::remove_file(&self.path)?;
            }
        } else if !self.matches {
            if self.prior.is_none() {
                move_private(output, &self.path)?;
            } else {
                fs::rename(output, &self.path)?;
            }
        }
        self.pin.sync()
    }
}
impl Session<'_> {
    fn check_publication(
        &self,
        s: &Stores,
        c: &Control,
        prior: Option<&Control>,
    ) -> Result<String> {
        require(!s.db[1].prepare("SELECT 1 FROM managed_files WHERE module_key=? AND file_id<>? AND lower(CASE WHEN logical_path<>'' THEN logical_path ELSE file_id||CASE WHEN file_extension='' THEN '' ELSE '.'||file_extension END END)=lower(?)")?.exists(params![self.module,c.file,c.path()])?,CONFLICT)?;
        let name = location(&s.db[3], c)?;
        require(!s.db[3].prepare("SELECT 1 FROM plugin_file_projections WHERE module_key=? AND file_id=? AND json_extract(descriptor,'$.stagingId') IS NOT NULL")?.exists(params![self.module,c.file])?,UNKNOWN)?;
        if prior.is_none() {
            self.check_location(s, &c.file, &name)?
        }
        Ok(name)
    }
    pub(super) fn finish_document(
        &self,
        base: &Path,
        stage: &Stage,
        decided: bool,
    ) -> Result<Value> {
        let mut ready = stage.clone();
        let c = &stage.control;
        require(
            stage.validated
                && stage.total.is_none_or(|n| n == stage.received)
                && c.size == stage.received,
            CONFLICT,
        )?;
        let source = stage.source(base)?;
        if !decided && open_file(&source)?.metadata()?.len() > stage.received {
            let _ = self.stage_prefix(base, stage)?;
        }
        let free = snapshots::available(base)?.1;
        let (prior, name) = self.locked(base, true, |s| {
            let prior = if decided {
                require(
                    self.current_file(s, &c.file)?
                        .is_some_and(|head| head.version == c.version),
                    CONFLICT,
                )?;
                if c.expected_revision > 0 {
                    Some(self.file_version(s, &c.file, Some(c.expected_revision))?)
                } else {
                    None
                }
            } else {
                self.parent(s, stage)?
            };
            let name = if decided {
                location(&s.db[3], c)?
            } else {
                self.check_publication(s, c, prior.as_ref())?
            };
            if !decided {
                stage.ensure_space(s, free, stage.received)?;
            }
            Ok((prior, name))
        })?;
        let destination = Destination::prepare(
            base.join("files").join(&self.module).join(&name),
            c,
            prior.as_ref(),
        )?;
        let scratch = Staging::new(&base.join("files/.platform"))?;
        let output = scratch.path.join("projection");
        let object = base.join("files").join(c.relative_object());
        let object_parent = object.parent().ok_or(UNSAFE)?;
        backup::ensure_dir(object_parent)?;
        let object_pin = Pin::new(object_parent)?;
        let source_pin = Pin::new(source.parent().ok_or(UNSAFE)?)?;
        let key = source_pin.placement_key(&source)?;
        let witness = if decided && (c.content_deleted || destination.matches) {
            require(
                recovery::hash_file(&source)? == (c.size, c.content_hash.clone()),
                MISMATCH,
            )?;
            file_id(&source)?
        } else if c.content_deleted || destination.matches {
            self.scan_document(base, c, &source, std::io::sink(), true)?
        } else {
            let mut projection = File::create_new(&output)?;
            let witness = self.scan_document(base, c, &source, &mut projection, true)?;
            projection.sync_all()?;
            #[cfg(test)]
            file_cache::measure(|w| w.projection_bytes += c.size);
            witness
        };
        let control = canonical(&c.value())?;
        let fingerprint = database::fingerprint(&self.installation, &self.module, &control)?;
        self.locked(base, true, |s| {
            require(
                source_pin.placement_key(&source)? == key && file_id(&source)? == witness,
                MISMATCH,
            )?;
            destination.verify()?;
            if !decided {
                self.parent(s, stage)?;
                require(
                    self.check_publication(s, c, prior.as_ref())? == name
                        && self.committed(s, &c.request)?.is_none(),
                    CONFLICT,
                )?;
                ready.intent = true;
                ready.total = Some(ready.received);
                ready.save(s, &self.installation)?;
                self.checkpoint("intent")?;
                if source != object {
                    object_pin.verify()?;
                    move_private(&source, &object)?;
                    object_pin.sync()?;
                    source_pin.sync()?;
                }
                self.checkpoint("version")?;
                require(file_id(&object)? == witness, MISMATCH)?;
                projection(
                    &s.db[3],
                    &self.installation,
                    c,
                    "preparing",
                    prior.as_ref(),
                    None,
                )?;
                self.checkpoint("preparing")?;
                let tx = s.db[1].unchecked_transaction()?;
                local_history::begin(&tx, &s.g.device_id, &c.request, &self.module, &c.value())?;
                self.record_version(s, c, prior.as_ref(), &control, &fingerprint, None)?;
                local_history::finish(&tx)?;
                self.check(true)?;
                tx.commit().map_err(|_| UNKNOWN)?;
                self.checkpoint("committed")?;
            } else {
                require(
                    self.current_file(s, &c.file)?
                        .is_some_and(|head| head.version == c.version)
                        && location(&s.db[3], c)? == name,
                    CONFLICT,
                )?;
            }
            self.check(true).map_err(|_| UNKNOWN)?;
            destination
                .install(&output, c.content_deleted)
                .map_err(|_| UNKNOWN)?;
            self.checkpoint("projected")?;
            self.cleanup(s, c, true).map_err(|_| UNKNOWN)?;
            self.checkpoint("cleaned")?;
            let mut result = c.committed();
            extend_revisions(&s.db[3], c, &mut result)?;
            Ok(result)
        })
    }
    pub(super) fn project_document(&self, base: &Path, c: &Control, v: &Value) -> Result<Value> {
        require(v["revision"] == c.revision(), CONFLICT)?;
        let name = self.locked(base, true, |s| location(&s.db[3], c))?;
        let target = v["path"].as_str().unwrap_or(&name);
        valid_path(target)?;
        let source = base.join("files").join(c.relative_object());
        let folder = base.join("files").join(&self.module);
        let destination = Destination::prepare(folder.join(&name), c, Some(c))?;
        let scratch = Staging::new(&base.join("files/.platform"))?;
        let output = scratch.path.join("projection");
        if !destination.matches && !c.content_deleted {
            let mut file = File::create_new(&output)?;
            self.scan_document(base, c, &source, &mut file, true)?;
            file.sync_all()?;
        }
        self.locked(base,true,|s|{
            require(self.current_file(s,&c.file)?.is_some_and(|head|head.version==c.version)&&location(&s.db[3],c)?==name&&!self.has_conflict(s,&c.file)?,CONFLICT)?;
            self.check_location(s,&c.file,target)?;
            destination.install(&output,c.content_deleted)?;
            projection(&s.db[3],&self.installation,c,"ready",None,None)?;
            if target!=name{self.move_projection(s,c,target,false)?}
            Ok(json!({"status":"ready","fileId":c.file,"revision":c.revision(),"versionId":c.version}))
        })
    }
}
