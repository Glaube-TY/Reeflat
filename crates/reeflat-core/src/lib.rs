pub mod account;
pub mod update;
pub mod workspace;

use reeflat_contract::Fault;
use std::{fs::File, path::PathBuf};

struct StagingPath(PathBuf);

impl StagingPath {
    fn create(folder: &std::path::Path) -> Result<(Self, File), Fault> {
        let path = folder.join(format!(".{}.stage", reeflat_contract::ordered_id()?));
        let file = File::create_new(&path).map_err(storage)?;
        Ok((Self(path), file))
    }
}

impl Drop for StagingPath {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn storage<T>(_: T) -> Fault {
    Fault::Storage
}
