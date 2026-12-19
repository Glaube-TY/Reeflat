use crate::Engine;
use reeflat_contract::{APP_VERSION, Fault, sha256};
use reeflat_core::{
    blob::{BLOCK, Blob, Objects},
    replication::{ColdPack, Head, Segment},
};
use serde::{Deserialize, de::DeserializeOwned};
use std::{io::Read, net::SocketAddrV4, time::Duration};
use ureq::Agent;

#[derive(Deserialize)]
pub struct Config {
    address: SocketAddrV4,
    token: String,
}

impl Config {
    pub fn environment() -> Result<Option<Self>, Fault> {
        let Ok(address) = std::env::var("REEFLAT_HUB") else {
            return Ok(None);
        };
        Ok(Some(Self {
            address: address.parse().map_err(|_| Fault::Invalid)?,
            token: std::env::var("REEFLAT_TOKEN").map_err(|_| Fault::Invalid)?,
        }))
    }

    pub fn private_file(path: &std::path::Path) -> Result<Option<Self>, Fault> {
        if !path.try_exists().map_err(|_| Fault::Storage)? {
            return Ok(None);
        }
        serde_json::from_reader(std::fs::File::open(path).map_err(|_| Fault::Storage)?)
            .map(Some)
            .map_err(|_| Fault::Invalid)
    }
}

pub(crate) struct Hub {
    base: String,
    authorization: String,
    agent: Agent,
}

fn transport(_: ureq::Error) -> Fault {
    Fault::Busy
}

impl Hub {
    pub(crate) fn new(config: Config) -> Result<Self, Fault> {
        let ip = config.address.ip();
        if !(ip.is_private() || ip.is_loopback())
            || config.token.len() < 24
            || !config.token.bytes().all(|b| b.is_ascii_graphic())
        {
            return Err(Fault::Invalid);
        }
        let agent = Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(6)))
            .build()
            .into();
        Ok(Self {
            agent,
            base: format!("http://{}/api/sync/{APP_VERSION}", config.address),
            authorization: format!("Bearer {}", config.token),
        })
    }

    fn get(&self, path: &str) -> Result<ureq::http::Response<ureq::Body>, Fault> {
        self.agent
            .get(format!("{}/{path}", self.base))
            .header("Authorization", &self.authorization)
            .call()
            .map_err(transport)
    }

    fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T, Fault> {
        let bytes = self
            .get(path)?
            .body_mut()
            .with_config()
            .limit((2 * BLOCK) as u64)
            .read_to_vec()
            .map_err(transport)?;
        serde_json::from_slice(&bytes).map_err(|_| Fault::Integrity)
    }

    fn transfer(
        &self,
        engine: &Engine,
        objects: &Objects,
        blob: Blob,
        upload: bool,
    ) -> Result<(), Fault> {
        let path = format!("objects/{}/{}", blob.digest, blob.size);
        let mut offset = if upload {
            self.json(&path)?
        } else {
            objects.offset(&blob)?
        };
        if offset > blob.size {
            return Err(Fault::Integrity);
        }
        let first = offset;
        while offset < blob.size {
            engine.check()?;
            let count = blob.block_len(offset)?;
            let next = if upload {
                let bytes = objects.block(&blob, offset)?;
                let checksum = sha256(bytes.as_slice())?;
                let mut reply = self
                    .agent
                    .put(format!("{}/{path}/{offset}/{checksum}", self.base))
                    .header("Authorization", &self.authorization)
                    .send(&bytes)
                    .map_err(transport)?;
                serde_json::from_reader(reply.body_mut().as_reader().take(32))
                    .map_err(|_| Fault::Integrity)?
            } else {
                let reply = self.get(&format!("{path}/{offset}"))?;
                let (headers, mut body) = reply.into_parts();
                let hash = headers
                    .headers
                    .get("x-block-sha256")
                    .and_then(|h| h.to_str().ok())
                    .ok_or(Fault::Integrity)?;
                let bytes = body
                    .with_config()
                    .limit(BLOCK as u64)
                    .read_to_vec()
                    .map_err(transport)?;
                objects.append(&blob, offset, &bytes, hash)?
            };
            if next < offset + count as u64 || next > blob.size {
                return Err(Fault::Integrity);
            }
            offset = next;
        }
        if first < offset {
            println!(
                "attachment upload={upload} offset={first} bytes={offset} sha256={}",
                blob.digest
            );
        }
        Ok(())
    }

    pub(crate) fn sync(&self, engine: &Engine) -> Result<(), Fault> {
        let objects = engine.lock()?.objects()?;
        let mut head: Head = self.json("head")?;
        loop {
            engine.check()?;
            let pending = engine.lock()?.outgoing()?;
            if pending.is_empty() {
                break;
            }
            for op in &pending {
                if let Some(blob) = Blob::reference(op)? {
                    self.transfer(engine, &objects, blob, true)?
                }
            }
            engine.check()?;
            let body = serde_json::to_vec(&pending).map_err(|_| Fault::Invalid)?;
            let mut reply = self
                .agent
                .post(format!("{}/push", self.base))
                .header("Authorization", &self.authorization)
                .header("Content-Type", "application/json")
                .send(&body)
                .map_err(transport)?;
            let ack: Head = serde_json::from_reader(reply.body_mut().as_reader().take(1024))
                .map_err(|_| Fault::Integrity)?;
            if ack.peer != head.peer || ack.watermark < head.watermark {
                return Err(Fault::Integrity);
            }
            engine.lock()?.confirm(&pending)?;
            head = ack;
        }
        head = self.json("head")?;
        if head.peer.len() != 32 || !head.peer.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(Fault::Integrity);
        }
        let cursor = engine.lock()?.cursor(&head.peer)?;
        let mut start = cursor.unwrap_or(0);
        if start > head.watermark {
            return Err(Fault::Integrity);
        }
        let mut cold = if cursor.is_none() || head.watermark - start > 1024 {
            let snapshot: Head = self.json("cold")?;
            if snapshot.peer != head.peer || snapshot.watermark < head.watermark {
                return Err(Fault::Integrity);
            }
            head = snapshot;
            println!("cold-request {head:?}");
            start = 0;
            Some(ColdPack::request(&*engine.lock()?, head.clone())?)
        } else {
            None
        };
        while start < head.watermark {
            engine.check()?;
            let page: Segment =
                self.json(&format!("segment/{}/{}/{start}", head.peer, head.watermark))?;
            start = page.verify(&head, start)?;
            for op in &page.ops {
                if let Some(blob) = Blob::reference(op)? {
                    self.transfer(engine, &objects, blob, false)?
                }
            }
            engine.check()?;
            if let Some(pack) = cold.as_mut() {
                pack.push(&page)?
            } else {
                engine.lock()?.incremental(&page)?
            }
        }
        if let Some(pack) = cold {
            let mut space = engine.lock()?;
            pack.publish(&mut space, || engine.begin_publish())?;
            println!("cold-published generation={}", space.manifest().active.id);
        }
        let active = engine.lock()?.cursor(&head.peer)?;
        if active != Some(head.watermark) {
            return Err(Fault::Integrity);
        }
        println!("active-watermark={}", head.watermark);
        Ok(())
    }
}
