use super::*;
use sha2::{Digest, Sha256};

pub struct Builtin {
    pub manifest: &'static str,
    pub source: &'static str,
    image: &'static [u8],
}

macro_rules! builtin {
    ($key:literal) => {
        Builtin {
            manifest: include_str!(concat!(env!("OUT_DIR"), "/", $key, "/plugin.json")),
            source: include_str!(concat!(env!("OUT_DIR"), "/", $key, "/main.js")),
            image: include_bytes!(concat!(env!("OUT_DIR"), "/", $key, "/main.qbc")),
        }
    };
}
pub static NOTES: Builtin = builtin!("notes");
pub static TASKS: Builtin = builtin!("tasks");
pub static ACCOUNTING: Builtin = builtin!("accounting");
pub static CALENDAR: Builtin = builtin!("calendar");
pub static CAPSULES: Builtin = builtin!("capsules");
pub static JOURNAL: Builtin = builtin!("journal");
pub static FILES: Builtin = builtin!("files");
pub static ASSISTANT: Builtin = builtin!("assistant");
pub static LAUNCHER: Builtin = builtin!("launcher");

impl Builtin {
    pub(super) fn decode(&self, source: &str) -> Result<Vec<u8>, Failure> {
        self.verify(source, self.image)
    }
    fn verify(&self, source: &str, image: &[u8]) -> Result<Vec<u8>, Failure> {
        let (hashes, compressed) = image.split_at_checked(64).ok_or(Failure::Source)?;
        if source != self.source
            || hashes[..32] != Sha256::digest(include_bytes!("../quickjs.wasm.gz"))[..]
            || hashes[32..] != Sha256::digest(source)[..]
        {
            return Err(Failure::Source);
        }
        let mut bytes = Vec::new();
        const LIMIT: usize = 2 << 20;
        GzDecoder::new(compressed)
            .take((LIMIT + 1) as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| Failure::Source)?;
        if !(1..=LIMIT).contains(&bytes.len()) {
            return Err(Failure::Source);
        }
        Ok(bytes)
    }
}

#[test]
fn fixed_images_match_only_their_own_sources_and_runtime() {
    let services = [
        &NOTES,
        &TASKS,
        &ACCOUNTING,
        &CALENDAR,
        &CAPSULES,
        &JOURNAL,
        &FILES,
        &LAUNCHER,
        &ASSISTANT,
    ];
    for service in services {
        for other in services {
            if !std::ptr::eq(service, other) {
                assert_eq!(service.decode(other.source), Err(Failure::Source));
                assert_eq!(
                    service.verify(service.source, other.image),
                    Err(Failure::Source)
                );
            }
        }
        assert!(service.decode(service.source).is_ok());
        assert_eq!(service.decode("true"), Err(Failure::Source));
        for index in [0, 32] {
            let mut damaged = service.image.to_vec();
            damaged[index] ^= 1;
            assert_eq!(
                service.verify(service.source, &damaged),
                Err(Failure::Source)
            );
        }
    }
}
