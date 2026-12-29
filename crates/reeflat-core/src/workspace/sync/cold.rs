use super::*;
pub const COLD_MEDIA: &str = "application/vnd.reeflat.cold-v2+segments";
const BLOCK: usize = BLOCK_BYTES;
const SEGMENT: usize = 64 << 20;
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
pub struct ColdCut {
    #[serde(rename = "epoch")]
    pub epoch: String,
    #[serde(rename = "latestSeq")]
    pub latest_seq: Sequence,
    #[serde(rename = "floorSeq")]
    pub floor_seq: Sequence,
    pub space: String,
    pub receiver: String,
    pub generation: String,
    pub hub: String,
    pub state: String,
    pub history: String,
    pub key: String,
}
impl ColdCut {
    pub fn id(&self) -> Result<String> {
        Ok(digest(
            [COLD_MEDIA.as_bytes(), b"\n", &encode(self)?].concat(),
        ))
    }
    pub fn check(
        &self,
        space: &str,
        receiver: &str,
        epoch: &str,
        hub: &str,
        generation: &str,
        key: &[u8],
    ) -> Result<()> {
        require(
            self.space == space
                && self.receiver == receiver
                && self.epoch == epoch
                && self.hub == hub
                && self.generation == generation
                && decode(&self.key)? == key
                && key.len() == 32
                && hash_valid(&self.state)
                && hash_valid(&self.history)
                && (0..=1).contains(&self.floor_seq.0)
                && self.latest_seq >= self.floor_seq
                && self.latest_seq.0 > 0,
            DENY,
        )
    }
}
fn seal(chain: &[u8]) -> Vec<u8> {
    [COLD_MEDIA.as_bytes(), b"\nseal\n", chain].concat()
}
fn advance(prior: &[u8], body: &[u8]) -> Vec<u8> {
    Sha256::new()
        .chain_update(prior)
        .chain_update(body)
        .finalize()
        .to_vec()
}
pub(super) fn frame(dst: &mut impl Write, body: &[u8]) -> Result<()> {
    require(body.len() <= MAX_PULL, LIMIT)?;
    dst.write_all(&(body.len() as u32).to_be_bytes())?;
    dst.write_all(body)?;
    Ok(())
}
pub(super) fn read_frame(src: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut prefix = [0; 4];
    src.read_exact(&mut prefix)?;
    let n = u32::from_be_bytes(prefix) as usize;
    require(n <= limit, LIMIT)?;
    let mut bytes = vec![0; n];
    src.read_exact(&mut bytes)?;
    Ok(bytes)
}
pub fn write_segments(
    cut: &ColdCut,
    key: &SigningKey,
    mut src: impl Read,
    mut dst: impl Write,
) -> Result<u64> {
    require(
        key.verifying_key().as_bytes().as_slice() == decode(&cut.key)?,
        DENY,
    )?;
    let mut chain = cut.id()?.into_bytes();
    let mut size = 0u64;
    let mut block = vec![0; BLOCK];
    loop {
        let n = src.read(&mut block[..BLOCK.min(SEGMENT - (size % SEGMENT as u64) as usize)])?;
        if n == 0 {
            break;
        }
        size = size
            .checked_add(n as u64)
            .filter(|n| *n <= i64::MAX as u64)
            .ok_or(LIMIT)?;
        chain = advance(&chain, &block[..n]);
        frame(&mut dst, &block[..n])?;
        dst.write_all(&chain)?;
        if size.is_multiple_of(SEGMENT as u64) {
            chain = advance(&chain, b"segment");
            frame(&mut dst, &[])?;
            dst.write_all(&chain)?
        }
    }
    frame(&mut dst, &[])?;
    dst.write_all(&key.sign(&seal(&chain)).to_bytes())?;
    Ok(size)
}
pub fn receive_segments(
    cut: &ColdCut,
    mut src: impl Read,
    mut dst: impl Write,
    capacity: u64,
) -> Result<u64> {
    let mut chain = cut.id()?.into_bytes();
    let mut size = 0u64;
    let mut segment = 0;
    loop {
        let block = read_frame(&mut src, BLOCK)?;
        if block.is_empty() {
            if segment != SEGMENT {
                break;
            }
            segment = 0;
            chain = advance(&chain, b"segment")
        } else {
            segment += block.len();
            size = size
                .checked_add(block.len() as u64)
                .filter(|n| *n <= i64::MAX as u64)
                .ok_or(LIMIT)?;
            require(segment <= SEGMENT && size <= capacity, LIMIT)?;
            chain = advance(&chain, &block);
        }
        let mut expected = [0; 32];
        src.read_exact(&mut expected)?;
        require(chain == expected, INTEGRITY)?;
        dst.write_all(&block)?
    }
    let mut signature = [0; 64];
    src.read_exact(&mut signature)?;
    verify_signature(&decode(&cut.key)?, &seal(&chain), &signature)?;
    require(src.read(&mut [0])? == 0, INTEGRITY)?;
    Ok(size)
}
