use super::*;
use ring::aead::{Aad, Nonce};

const PREFIX_SIZE: usize = 30;
const TAG: usize = 16;
pub(crate) const REQUEST: u8 = 1;
pub(crate) const RESPONSE: u8 = 2;
pub(crate) const TRANSFER: u8 = 3;
pub(crate) const CONFIRMATION: u8 = 4;

fn frame_context(index: u64, bytes: usize, last: bool) -> (Nonce, [u8; 13]) {
    let mut header = [0; 13];
    header[..8].copy_from_slice(&index.to_be_bytes());
    header[8..12].copy_from_slice(&(bytes as u32).to_be_bytes());
    header[12] = u8::from(last);
    let mut nonce = [0; 12];
    nonce[4..].copy_from_slice(&index.to_be_bytes());
    (Nonce::assume_unique_for_key(nonce), header)
}

pub(super) fn packet_length(length: usize) -> Result<usize> {
    require(length <= MAX_PULL + 16384, LIMIT)?;
    Ok(PREFIX_SIZE + length + TAG * length.div_ceil(BLOCK_BYTES).max(1))
}

impl SyncKey {
    pub(crate) fn seal_frames(&self, kind: u8, scope: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
        let mut packet = Vec::with_capacity(packet_length(plain.len())?);
        packet.extend_from_slice(b"RFS1");
        packet.extend([kind, 0]);
        packet.extend_from_slice(&(plain.len() as u64).to_be_bytes());
        packet.resize(PREFIX_SIZE, 0);
        getrandom::fill(&mut packet[14..]).map_err(|_| INTEGRITY)?;
        let cipher = self.purpose(&[packet.as_slice(), scope].concat())?;
        let mut position = 0;
        loop {
            let end = (position + BLOCK_BYTES).min(plain.len());
            let start = packet.len();
            packet.extend_from_slice(&plain[position..end]);
            let (nonce, header) = frame_context(
                (position / BLOCK_BYTES) as u64,
                end - position,
                end == plain.len(),
            );
            let tag = cipher
                .seal_in_place_separate_tag(nonce, Aad::from(header), &mut packet[start..])
                .map_err(|_| INTEGRITY)?;
            packet.extend_from_slice(tag.as_ref());
            if end == plain.len() {
                return Ok(packet);
            }
            position = end;
        }
    }

    pub(crate) fn open_frames(&self, kind: u8, scope: &[u8], packet: &[u8]) -> Result<Vec<u8>> {
        let prefix = packet.get(..PREFIX_SIZE).ok_or(INTEGRITY)?;
        require(
            &prefix[..4] == b"RFS1" && prefix[4] == kind && prefix[5] == 0,
            VERSION,
        )?;
        let length = usize::try_from(u64::from_be_bytes(
            prefix[6..14].try_into().map_err(|_| INVALID)?,
        ))
        .map_err(|_| LIMIT)?;
        require(packet.len() == packet_length(length)?, INTEGRITY)?;
        let cipher = self.purpose(&[prefix, scope].concat())?;
        let mut plain = Vec::with_capacity(length + TAG);
        for (index, block) in packet[PREFIX_SIZE..].chunks(BLOCK_BYTES + TAG).enumerate() {
            let start = plain.len();
            let end = start + block.len().checked_sub(TAG).ok_or(INTEGRITY)?;
            let (nonce, header) = frame_context(index as u64, end - start, end == length);
            plain.extend_from_slice(block);
            cipher
                .open_in_place(nonce, Aad::from(header), &mut plain[start..])
                .map_err(|_| INTEGRITY)?;
            plain.truncate(end);
        }
        require(plain.len() == length, INTEGRITY)?;
        Ok(plain)
    }
}

#[test]
fn authenticated_windows_reject_splices_and_stale_context() -> Result<()> {
    let key = SyncKey::import(&B64.encode([31; 48]))?;
    for size in [0, 1, BLOCK_BYTES, BLOCK_BYTES + 1, WINDOW_BYTES] {
        let plain = vec![12; size];
        let packet = key.seal_frames(REQUEST, b"current", &plain)?;
        let mut other = key.seal_frames(REQUEST, b"current", &plain)?;
        assert_ne!(packet, other);
        assert_eq!(key.open_frames(REQUEST, b"current", &packet)?, plain);
        assert!(key.open_frames(REQUEST, b"old", &packet).is_err());
        assert!(key.open_frames(RESPONSE, b"current", &packet).is_err());
        assert!(
            key.open_frames(REQUEST, b"current", &packet[..packet.len() - 1])
                .is_err()
        );
        other[PREFIX_SIZE..].copy_from_slice(&packet[PREFIX_SIZE..]);
        assert!(key.open_frames(REQUEST, b"current", &other).is_err());
        for index in [0, 5, 6, 13, 14, PREFIX_SIZE, packet.len() - 1] {
            let mut corrupt = packet.clone();
            corrupt[index] ^= 1;
            assert!(key.open_frames(REQUEST, b"current", &corrupt).is_err());
        }
        if size == WINDOW_BYTES {
            let mut reordered = packet;
            reordered[PREFIX_SIZE..].rotate_left(BLOCK_BYTES + TAG);
            assert!(key.open_frames(REQUEST, b"current", &reordered).is_err());
        }
    }
    Ok(())
}
