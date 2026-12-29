use super::*;
use std::io::{Seek, SeekFrom};

pub(super) struct Entry {
    pub offset: u64,
    pub packed: u64,
    pub length: u64,
    pub method: u16,
    pub crc: u32,
    pub blocks: Vec<[u8; 32]>,
}

fn half(bytes: &[u8], start: usize) -> u16 {
    u16::from_le_bytes(bytes[start..start + 2].try_into().unwrap())
}

fn word(bytes: &[u8], start: usize) -> u32 {
    u32::from_le_bytes(bytes[start..start + 4].try_into().unwrap())
}

fn wide(bytes: &[u8], start: usize) -> u64 {
    u64::from_le_bytes(bytes[start..start + 8].try_into().unwrap())
}

fn header<const N: usize>(source: &mut (impl Read + Seek), start: u64) -> Result<[u8; N]> {
    let mut bytes = [0; N];
    source.seek(SeekFrom::Start(start)).map_err(|_| PACKAGE)?;
    source.read_exact(&mut bytes).map_err(|_| PACKAGE)?;
    Ok(bytes)
}

fn directory(source: &mut (impl Read + Seek), length: u64) -> Result<(usize, u64, u64)> {
    let mut end = length.checked_sub(22).ok_or(PACKAGE)?;
    let footer = header::<22>(source, end)?;
    let count = half(&footer, 10);
    let size = word(&footer, 12) as u64;
    let mut start = word(&footer, 16) as u64;
    require(
        word(&footer, 0) == 0x06054b50
            && word(&footer, 4) == 0
            && half(&footer, 8) == count
            && (2..=257).contains(&count)
            && half(&footer, 20) == 0
            && size <= u64::from(count) * (46 + 240 + 28),
        PACKAGE,
    )?;
    if start == u64::from(u32::MAX) {
        end = end.checked_sub(76).ok_or(PACKAGE)?;
        let marker = header::<76>(source, end)?;
        require(
            word(&marker, 0) == 0x06064b50
                && wide(&marker, 4) == 44
                && half(&marker, 14) == 45
                && wide(&marker, 16) == 0
                && wide(&marker, 24) == u64::from(count)
                && wide(&marker, 32) == u64::from(count)
                && wide(&marker, 40) == size
                && word(&marker, 56) == 0x07064b50
                && word(&marker, 60) == 0
                && wide(&marker, 64) == end
                && word(&marker, 72) == 1,
            PACKAGE,
        )?;
        start = wide(&marker, 48);
        require(start >= u64::from(u32::MAX), PACKAGE)?;
    }
    require(start.checked_add(size) == Some(end), PACKAGE)?;
    Ok((usize::from(count), start, end))
}

fn extra(source: &mut impl Read, size: usize, fields: &mut [u64]) -> Result<()> {
    let mut bytes = [0; 28];
    require(size <= bytes.len(), PACKAGE)?;
    source.read_exact(&mut bytes[..size]).map_err(|_| PACKAGE)?;
    if size > 0 {
        require(
            size >= 12 && half(&bytes, 0) == 1 && usize::from(half(&bytes, 2)) + 4 == size,
            PACKAGE,
        )?;
    }
    let mut offset = 4;
    for value in fields {
        if *value == u64::from(u32::MAX) {
            require(offset + 8 <= size, PACKAGE)?;
            *value = wide(&bytes, offset);
            require(*value >= u64::from(u32::MAX), PACKAGE)?;
            offset += 8;
        }
    }
    require(offset == size.max(4), PACKAGE)
}

fn local_entry(
    source: &mut (impl Read + Seek),
    record: &[u8; 46],
    name: &[u8],
    start: u64,
    limit: u64,
    length: u64,
    packed: u64,
) -> Result<(Entry, u64)> {
    let local = header::<30>(source, start)?;
    let extension = usize::from(half(&local, 28));
    let mut raw = vec![0; name.len()];
    source.read_exact(&mut raw).map_err(|_| PACKAGE)?;
    let method = half(record, 10);
    require(
        word(&local, 0) == 0x04034b50
            && local[4..14] == record[6..16]
            && usize::from(half(&local, 26)) == name.len()
            && raw == name
            && matches!(method, 0 | 8)
            && (method == 8 || packed == length)
            && length <= packed.saturating_mul(100),
        PACKAGE,
    )?;
    let offset = start
        .checked_add((30 + name.len() + extension) as u64)
        .ok_or(PACKAGE)?;
    let mut next = offset.checked_add(packed).ok_or(PACKAGE)?;
    require(next <= limit, PACKAGE)?;
    if local[6] & 8 != 0 {
        require(
            extension == 0
                && local[14..26] == [0; 12]
                && !record[20..28].chunks_exact(4).any(|part| part == [255; 4]),
            PACKAGE,
        )?;
        let descriptor = header::<16>(source, next)?;
        require(
            word(&descriptor, 0) == 0x08074b50 && descriptor[4..] == record[16..28],
            PACKAGE,
        )?;
        next = next.checked_add(16).ok_or(PACKAGE)?;
        require(next <= limit, PACKAGE)?;
    } else {
        require(local[14..26] == record[16..28], PACKAGE)?;
        let mut lengths = [word(&local, 22) as u64, word(&local, 18) as u64];
        extra(source, extension, &mut lengths)?;
        require(lengths == [length, packed], PACKAGE)?;
    }
    Ok((
        Entry {
            offset,
            packed,
            length,
            method,
            crc: word(record, 16),
            blocks: Vec::new(),
        },
        next,
    ))
}

pub(super) fn index(
    source: &mut (impl Read + Seek),
    length: u64,
) -> Result<BTreeMap<String, Entry>> {
    let (count, start, end) = directory(source, length)?;
    let mut cursor = start;
    let mut offset = 0;
    let mut names = BTreeSet::new();
    let mut entries = BTreeMap::new();
    for _ in 0..count {
        let record = header::<46>(source, cursor)?;
        let name_length = usize::from(half(&record, 28));
        let extension = usize::from(half(&record, 30));
        let mode = word(&record, 38);
        let version = half(&record, 6);
        require(
            word(&record, 0) == 0x02014b50
                && (version <= 20 || version == 45)
                && (extension == 0 || version == 45)
                && half(&record, 8) & !0x808 == 0
                && word(&record, 32) == 0
                && (1..=240).contains(&name_length)
                && matches!(mode >> 28, 0 | 8)
                && mode & 0x58 == 0,
            PACKAGE,
        )?;
        let mut raw = vec![0; name_length];
        source.read_exact(&mut raw).map_err(|_| PACKAGE)?;
        let name = String::from_utf8(raw).map_err(|_| PACKAGE)?;
        require(
            valid_path(&name) && names.insert(name.to_ascii_lowercase()),
            PACKAGE,
        )?;
        let mut fields = [
            word(&record, 24) as u64,
            word(&record, 20) as u64,
            word(&record, 42) as u64,
        ];
        extra(source, extension, &mut fields)?;
        cursor = cursor
            .checked_add((46 + name_length + extension) as u64)
            .ok_or(PACKAGE)?;
        require(cursor <= end && fields[2] == offset, PACKAGE)?;
        let (entry, next) = local_entry(
            source,
            &record,
            name.as_bytes(),
            offset,
            start,
            fields[0],
            fields[1],
        )?;
        offset = next;
        entries.insert(name, entry);
    }
    for name in &names {
        require(
            !name
                .match_indices('/')
                .any(|(end, _)| names.contains(&name[..end])),
            PACKAGE,
        )?;
    }
    require(cursor == end && offset == start, PACKAGE)?;
    Ok(entries)
}
