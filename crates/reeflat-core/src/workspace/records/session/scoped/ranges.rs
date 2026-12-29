use super::*;
use std::io::{Seek, SeekFrom};

pub(super) fn quantity(bytes: u64) -> Value {
    if bytes > 9_007_199_254_740_991 {
        json!(bytes.to_string())
    } else {
        json!(bytes)
    }
}

impl Session<'_> {
    fn checked_read(&self, input: &Value) -> Result<Option<(PathBuf, String, String)>> {
        let stores = self.root.inner.lock().unwrap();
        stores.check()?;
        let path = string(input, "path");
        let scope = string(input, "scope");
        require(
            !stores.db[3]
                .prepare_cached(
                    "SELECT 1 FROM plugin_scoped_file_requests
             WHERE installation_id=? AND module_key=? AND path=? AND scope=? AND phase='prepared'",
                )?
                .exists(params![self.installation, self.module, path, scope])?,
            UNKNOWN,
        )?;
        let Some((file, grant)) = self.scoped_path(&stores, scope, path, false)? else {
            return Ok(None);
        };
        if !present(&file)? {
            return Ok(None);
        }
        Ok(Some((file, grant, stores.g.generation.clone())))
    }

    pub(in crate::workspace::records::session) fn scoped_range(
        &self,
        input: &Value,
    ) -> Result<Value> {
        let Some(target) = self.checked_read(input)? else {
            require(input["readProof"].is_null(), EXTERNAL)?;
            return Ok(Value::Null);
        };
        let path = &target.0;
        let pin = Pin::new(path.parent().ok_or(UNSAFE)?)?;
        let mut file = open_file(path)?;
        let size = file.metadata()?.len();
        let position = number(input, "offset") as u64;
        require(position <= size, ARG)?;
        let placement = pin.placement_key(path)?;
        let marker = encode(&(
            "scoped",
            &target,
            &self.installation,
            &self.module,
            &placement,
            size,
        ))?;
        let proof = STANDARD.encode(ring::hmac::sign(&self.root.cursor_key, &marker));
        require(
            input["readProof"].as_str().is_none_or(|key| key == proof),
            EXTERNAL,
        )?;
        let cached = {
            let mut pool = self.root.file_cache.lock().unwrap();
            pool.expire();
            pool.ranges
                .get(&proof)
                .filter(|(owner, _, _)| owner == &self.installation)
                .map(|(_, sum, _)| sum.clone())
        };
        let checksum = if let Some(sum) = cached {
            sum
        } else {
            let (length, sum) = recovery::hash_input(&mut file)?;
            require(length == size, EXTERNAL)?;
            sum
        };
        require(
            input["expectedHash"]
                .as_str()
                .is_none_or(|expected| checksum == expected),
            EXTERNAL,
        )?;
        let mut info = json!({
            "path":input["path"],"scope":input["scope"],"contentHash":checksum,
            "size":quantity(size),"readProof":proof
        });
        let capacity = 15100usize.checked_sub(encode(&info)?.len()).ok_or(LIMIT)?;
        let text = input["encoding"] != "base64";
        let bound = if text { capacity / 6 } else { capacity / 4 * 3 };
        require(bound >= 4, LIMIT)?;
        let length = (size - position).min(FRAME.min(bound) as u64) as usize;
        let mut bytes = vec![0; length];
        file.seek(SeekFrom::Start(position))?;
        file.read_exact(&mut bytes)?;
        if text {
            if let Err(error) = std::str::from_utf8(&bytes) {
                require(
                    error.error_len().is_none()
                        && position + (length as u64) < size
                        && error.valid_up_to() > 0,
                    ARG,
                )?;
                bytes.truncate(error.valid_up_to());
            }
            info["text"] = json!(std::str::from_utf8(&bytes).map_err(|_| ARG)?);
        } else {
            info["contentBase64"] = json!(STANDARD.encode(&bytes));
        }
        let next = position + bytes.len() as u64;
        let offset = |n: u64| {
            if input["offset"].is_string() {
                json!(n.to_string())
            } else {
                quantity(n)
            }
        };
        info["offset"] = offset(position);
        info["nextOffset"] = if next == size {
            Value::Null
        } else {
            offset(next)
        };
        require(
            self.checked_read(input)?.as_ref() == Some(&target)
                && identity(&file)? == file_id(path)?
                && size == file.metadata()?.len()
                && placement == pin.placement_key(path)?,
            EXTERNAL,
        )?;
        let mut pool = self.root.file_cache.lock().unwrap();
        pool.expire();
        if pool.ranges.len() >= 128
            && !pool.ranges.contains_key(&proof)
            && let Some(oldest) = pool
                .ranges
                .iter()
                .min_by_key(|(_, (_, _, t))| t)
                .map(|(k, _)| k.clone())
        {
            pool.ranges.remove(&oldest);
        }
        pool.ranges.insert(
            proof,
            (
                self.installation.clone(),
                checksum,
                std::time::Instant::now(),
            ),
        );
        Ok(info)
    }
}
