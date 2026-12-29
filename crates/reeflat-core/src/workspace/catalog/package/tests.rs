use super::*;
use std::io::{Seek, SeekFrom};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn fixture(path: &Path, method: CompressionMethod, body: &[u8]) {
    let description = json!({
        "format":1,"key":"atlas","version":"1.0.0","minAppVersion":"0.0.1",
        "name":{"en":"Atlas","zh":"图集"},"runtime":"none","entry":null,"maxInstances":null,
        "operations":[],"providedApis":[],"apiDependencies":[],"dependencies":[],"views":[],
        "configuration":[],"intervals":[],"storage":null,"defaultViewKey":null,
        "resources":{"atlas":"static/atlas.bin"},
        "files":{"static/atlas.bin":{"size":body.len(),"sha256":digest(body)}}
    });
    let mut writer = ZipWriter::new(File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(method);
    writer.start_file("static/atlas.bin", options).unwrap();
    writer.write_all(body).unwrap();
    writer.start_file("plugin.json", options).unwrap();
    writer
        .write_all(description.to_string().as_bytes())
        .unwrap();
    writer.finish().unwrap();
}

#[test]
fn indexed_resources_are_bound_to_verified_content() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("atlas.zip");
    let key = "static/atlas.bin";
    let mut bytes = vec![0; (2 << 20) + 5];
    getrandom::fill(&mut bytes).unwrap();
    for method in [CompressionMethod::Stored, CompressionMethod::Deflated] {
        fixture(&path, method, &bytes);
        let before = counts();
        let package = Package::open(&path, false)?;
        let installed = directory.path().join("installed");
        fs::create_dir_all(&installed)?;
        let installed_path = installed.join("package.zip");
        fs::rename(&path, &installed_path)?;
        package.set_cache_dir(&installed);
        assert_eq!(package.files.len(), 0);
        assert_eq!(package.resource_size(key)?, bytes.len() as u64);
        assert_eq!(package.resource_digest(key)?, digest(&bytes));
        let after = counts();
        assert_eq!(after, (before.0 + 1, before.1 + 1));
        for n in 1..=8 {
            let start = (1 << 20) - n;
            assert_eq!(
                package.resource_range(key, start as u64, 20)?,
                bytes[start..start + 20]
            );
        }
        let after_reads = counts();
        assert_eq!(after, after_reads);
        assert_eq!(
            package.resource_range(key, (2 << 20) + 5, 0)?,
            Vec::<u8>::new()
        );
        assert!(package.resource_range(key, (2 << 20) + 5, 1).is_err());
        assert!(package.resource_range(key, u64::MAX, 3).is_err());
        assert!(package.resource_range(key, 0, (1 << 20) + 1).is_err());
        assert!(package.resource_range("plugin.json", 0, 1).is_err());
        assert!(package.resource_range("../atlas.bin", 0, 1).is_err());
        let mirror = directory.path().join("mirror.zip");
        package.copy_to(&mut File::create(&mirror)?)?;
        assert_eq!(Package::open(&mirror, false)?.digest(), package.digest());
        if method == CompressionMethod::Stored {
            let offset = package.store.entries[key].offset;
            let mut changed = File::options().write(true).open(&installed_path)?;
            changed.seek(SeekFrom::Start(offset))?;
            changed.write_all(&[bytes[0] ^ 1])?;
            assert!(package.resource_range(key, 0, 1).is_err());
            assert!(package.read_at(offset, 1).is_err());
        }
        println!(
            "RESOURCE {}",
            json!({"reads":8,"archiveReopens":after_reads.0-after.0,"archiveExpansionsDuringReads":after_reads.1-after.1,"bytes":bytes.len(),"method":format!("{method:?}")})
        );
    }
    Ok(())
}

#[test]
fn excess_expansion_is_rejected_before_decoding() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("bomb.zip");
    fixture(&path, CompressionMethod::Deflated, &vec![0; 1 << 20]);
    assert!(path.metadata()?.len() * 100 < 1 << 20);
    assert_eq!(Package::open(&path, false).err(), Some(PACKAGE));
    Ok(())
}

#[test]
fn zip64_directory_tracks_offsets_through_a_virtual_four_gib_member() -> Result<()> {
    const GAP: u64 = 1 << 32;
    struct VirtualPackage(Cursor<Vec<u8>>);
    impl Read for VirtualPackage {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(bytes)
        }
    }
    impl Seek for VirtualPackage {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            let SeekFrom::Start(offset) = position else {
                return Err(std::io::ErrorKind::InvalidInput.into());
            };
            self.0.set_position(offset % GAP);
            Ok(offset)
        }
    }
    let mut bytes = Vec::new();
    let mut central = Vec::new();
    for (name, first) in [("atlas.bin", true), ("plugin.json", false)] {
        let mut header = [0; 30];
        header[..4].copy_from_slice(b"PK\x03\x04");
        header[4] = 45;
        header[26] = name.len() as u8;
        let mut fields = vec![1, 0, if first { 16 } else { 8 }, 0];
        if first {
            header[18..26].fill(255);
            header[28] = 20;
            fields.extend(GAP.to_le_bytes());
            fields.extend(GAP.to_le_bytes());
        } else {
            fields.extend((GAP + bytes.len() as u64).to_le_bytes());
        }
        let mut record = [0; 46];
        record[..4].copy_from_slice(b"PK\x01\x02");
        record[6..30].copy_from_slice(&header[4..28]);
        record[30] = fields.len() as u8;
        if !first {
            record[42..].fill(255);
        }
        bytes.extend(header);
        bytes.extend(name.as_bytes());
        if first {
            bytes.extend(&fields);
        }
        central.extend(record);
        central.extend(name.as_bytes());
        central.extend(fields);
    }
    let start = GAP + bytes.len() as u64;
    let size = central.len() as u64;
    bytes.extend(central);
    let mut end = [0; 98];
    end[..4].copy_from_slice(b"PK\x06\x06");
    end[4] = 44;
    end[14] = 45;
    end[24] = 2;
    end[32] = 2;
    end[40..48].copy_from_slice(&size.to_le_bytes());
    end[48..56].copy_from_slice(&start.to_le_bytes());
    end[56..60].copy_from_slice(b"PK\x06\x07");
    end[64..72].copy_from_slice(&(start + size).to_le_bytes());
    end[72] = 1;
    end[76..80].copy_from_slice(b"PK\x05\x06");
    end[84] = 2;
    end[86] = 2;
    end[88..92].copy_from_slice(&(size as u32).to_le_bytes());
    end[92..96].fill(255);
    bytes.extend(end);
    let length = GAP + bytes.len() as u64;
    let mut source = VirtualPackage(Cursor::new(bytes));
    let index = archive::index(&mut source, length)?;
    assert_eq!(index["atlas.bin"].length, GAP);
    assert_eq!(index["plugin.json"].offset, start);
    let wide_offset = (start + size - GAP - 8) as usize;
    source.0.get_mut()[wide_offset] ^= 1;
    assert!(archive::index(&mut source, length).is_err());
    Ok(())
}
