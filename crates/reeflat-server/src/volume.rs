use super::*;
use reeflat_core::workspace::{ApplicationSettings, Generation, SecretProtector};
use std::{
    fs::{self, File},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Serve,
    Init,
    Bind,
}

pub struct Volume {
    pub path: PathBuf,
    pub settings: PathBuf,
    pub key: Arc<VolumeKey>,
    pub expected: Option<String>,
    pub workbench: bool,
}

fn check_path(path: &Path) -> Result<()> {
    for parent in path.ancestors() {
        if parent.as_os_str().is_empty() {
            continue;
        }
        match parent.symlink_metadata() {
            Ok(meta) if meta.is_dir() && !meta.is_symlink() => (),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            _ => return Err("请使用独立的本地目录，不能使用文件或符号链接".into()),
        }
    }
    Ok(())
}
fn writable(path: &Path) -> Result<()> {
    let folder = if path.try_exists()? {
        path
    } else {
        path.parent().ok_or("挂载缺失")?
    };
    if !folder.is_dir() || folder.metadata()?.permissions().readonly() {
        return Err("目录不可写".into());
    }
    #[cfg(unix)]
    {
        let directory = std::ffi::CString::new(folder.as_os_str().as_encoded_bytes())?;
        if unsafe { libc::access(directory.as_ptr(), libc::W_OK | libc::X_OK) } != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    Ok(())
}
fn empty(path: &Path) -> Result<bool> {
    Ok(!path.try_exists()? || path.read_dir()?.next().is_none())
}
fn read(path: &Path) -> Result<Vec<u8>> {
    let info = path.symlink_metadata()?;
    if !info.is_file() || info.len() > 4096 {
        return Err("卷标识或配对收据无效".into());
    }
    Ok(fs::read(path)?)
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
impl Volume {
    fn receipt(&self) -> PathBuf {
        self.settings.join("volume.receipt")
    }
    fn marker(&self) -> PathBuf {
        self.path.join(".reeflat-volume")
    }
    fn scope(&self) -> Result<String> {
        let marker = String::from_utf8(read(&self.marker())?)?;
        if !reeflat_contract::identity::is_id(&marker) {
            return Err("无效卷标识".into());
        }
        Ok(format!(
            "reeflat-volume:{}:{marker}",
            if self.workbench { "workbench" } else { "hub" }
        ))
    }
    pub fn paired(&self, space: &str) -> Result<()> {
        if self.expected.as_deref().is_some_and(|id| id != space)
            || self
                .key
                .unprotect(&self.scope()?, &read(&self.receipt())?)
                .map_err(|e| e.0)?
                != space.as_bytes()
        {
            return Err("空间与配置不匹配".into());
        }
        Ok(())
    }
    fn verify(&self) -> Result<Generation> {
        let generation =
            Generation::decode(&read(&self.path.join("reeflat.json"))?, self.key.as_ref())
                .map_err(|e| e.0)?;
        self.paired(&generation.space_id)?;
        let generation_dir = self
            .path
            .join("database/generations")
            .join(&generation.generation);
        check_path(&generation_dir)?;
        for role in ["core", "state", "index", "runtime"] {
            let info = generation_dir
                .join(format!("{role}.sqlite"))
                .symlink_metadata()?;
            if !info.is_file() || info.len() == 0 {
                return Err("空间缺少数据库".into());
            }
        }
        if self.path.join(".reeflat-creating").try_exists()?
            || !self
                .settings
                .join("application-settings.sqlite")
                .symlink_metadata()?
                .is_file()
        {
            return Err("卷不完整".into());
        }
        Ok(generation)
    }
    fn commit(&self, mut lock: File, space: &str) -> Result<()> {
        let bytes = self
            .key
            .protect(&self.scope()?, space.as_bytes())
            .map_err(|e| e.0)?;
        lock.write_all(&bytes)?;
        lock.sync_all()?;
        fs::rename(self.settings.join(".pairing"), self.receipt())?;
        sync_dir(&self.settings)?;
        Ok(())
    }
    pub fn transition(&self, previous: &str, root: &Root) -> Result<()> {
        let active = root.ready_generation().map_err(|e| e.0)?;
        if active.space_id != previous {
            if self.expected.is_some() || active.join_receipt.is_empty() {
                return Err("空间已更换，请检查挂载".into());
            }
            let lock = self.lock()?;
            self.paired(previous)?;
            self.commit(lock, &active.space_id)?;
        }
        Ok(())
    }
    fn lock(&self) -> Result<File> {
        let lock = File::create_new(self.settings.join(".pairing"))?;
        lock.try_lock()?;
        sync_dir(&self.settings)?;
        Ok(lock)
    }
    pub fn open(&self, action: Action) -> Result<Option<Arc<Root>>> {
        check_path(&self.path)?;
        check_path(&self.settings)?;
        if self.settings.starts_with(&self.path)
            || self.path.starts_with(&self.settings)
            || self
                .expected
                .as_ref()
                .is_some_and(|id| !reeflat_contract::identity::is_id(id))
            || self.settings.join(".pairing").try_exists()?
        {
            return Err("目录重叠、标识无效或上次配对未完成".into());
        }
        writable(&self.path)?;
        writable(&self.settings)?;
        if self.receipt().try_exists()? || action == Action::Serve {
            if !self.receipt().symlink_metadata()?.is_file() {
                return Err("收据无效".into());
            }
            let receipt = File::options()
                .read(true)
                .write(true)
                .open(self.receipt())?;
            receipt.try_lock_shared()?;
            let generation = self.verify()?;
            if action == Action::Init {
                return Ok(None);
            }
            if action == Action::Bind {
                return Err("已有配对收据".into());
            }
            let root = Root::open(
                &self.path,
                Intent::Resume {
                    expected: &generation.space_id,
                },
                self.key.clone(),
            )
            .map_err(|e| e.0)?;
            self.paired(&root.generation().space_id)?;
            return Ok(Some(Arc::new(root)));
        }
        let device;
        let intent = if action == Action::Bind {
            let expected = self
                .expected
                .as_deref()
                .ok_or("绑定旧卷必须提供原空间标识")?;
            let old_hub = !self.workbench && empty(&self.settings)?;
            if self.marker().try_exists()?
                || (!old_hub
                    && !self
                        .settings
                        .join("application-settings.sqlite")
                        .symlink_metadata()?
                        .is_file())
                || Generation::decode(&read(&self.path.join("reeflat.json"))?, self.key.as_ref())
                    .map_err(|e| e.0)?
                    .space_id
                    != expected
            {
                return Err("仅可显式绑定完整未配对的旧卷".into());
            }
            if old_hub && !self.settings.try_exists()? {
                fs::create_dir(&self.settings)?;
                sync_dir(self.settings.parent().ok_or("配置路径无效")?)?
            }
            Intent::Resume { expected }
        } else {
            if !empty(&self.path)? || !empty(&self.settings)? {
                return Err("数据与配置目录必须同时为空".into());
            }
            if !self.settings.try_exists()? {
                fs::create_dir(&self.settings)?;
                sync_dir(self.settings.parent().ok_or("配置路径无效")?)?
            }
            if let Some(space) = self.expected.as_deref() {
                device = reeflat_contract::ordered_id().map_err(|_| "设备标识无效")?;
                Intent::Join {
                    space,
                    device: &device,
                }
            } else {
                Intent::Create
            }
        };
        let lock = self.lock()?;
        if self.receipt().try_exists()? {
            return Err("卷已被另一个初始化进程占用".into());
        }
        let root = Root::open(&self.path, intent, self.key.clone()).map_err(|e| e.0)?;
        let generation = root.ready_generation().map_err(|e| e.0)?;
        ApplicationSettings::open(&self.settings)
            .and_then(|settings| settings.installation())
            .map_err(|e| e.0)?;
        let mut marker = File::create_new(self.marker())?;
        marker.write_all(
            reeflat_contract::ordered_id()
                .map_err(|_| "卷标识无效")?
                .as_bytes(),
        )?;
        marker.sync_all()?;
        sync_dir(&self.path)?;
        self.commit(lock, &generation.space_id)?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(path: &Path, byte: u8) -> Result<Arc<VolumeKey>> {
        fs::write(path, [byte; 32])?;
        Ok(Arc::new(VolumeKey::read(path).map_err(|e| e.0)?))
    }
    fn reject(volume: &Volume) {
        for action in [Action::Serve, Action::Init, Action::Bind] {
            assert!(volume.open(action).is_err(), "{action:?}")
        }
    }
    #[test]
    fn paired_failures_never_recreate() -> Result<()> {
        let area = tempfile::tempdir()?;
        let parent = area.path();
        let mut volume = Volume {
            path: parent.join("root"),
            settings: parent.join("config"),
            key: key(&parent.join("key"), 7)?,
            expected: Some(reeflat_contract::ordered_id().unwrap()),
            workbench: true,
        };
        fs::create_dir(&volume.path)?;
        assert!(volume.open(Action::Serve).is_err());
        let stranger = volume.path.join("important");
        fs::write(&stranger, "original")?;
        reject(&volume);
        assert_eq!(fs::read_to_string(&stranger)?, "original");
        fs::remove_file(stranger)?;
        fs::create_dir(&volume.settings)?;
        let lock = volume.lock()?;
        reject(&volume);
        drop(lock);
        reject(&volume);
        fs::remove_file(volume.settings.join(".pairing"))?;
        volume.open(Action::Init)?;
        let space = volume.expected.clone().unwrap();
        let receipt = fs::read(volume.receipt())?;
        assert_eq!(
            volume.open(Action::Serve)?.unwrap().generation().space_id,
            space
        );
        volume.key = key(&parent.join("wrong"), 8)?;
        reject(&volume);
        volume.key = key(&parent.join("key"), 7)?;
        volume.expected = Some(reeflat_contract::ordered_id().unwrap());
        reject(&volume);
        volume.expected = Some(space);
        volume.workbench = false;
        reject(&volume);
        volume.workbench = true;
        for lost in [
            volume.path.clone(),
            volume.settings.clone(),
            volume.receipt(),
            volume.marker(),
        ] {
            let backup = parent.join("offline");
            fs::rename(&lost, &backup)?;
            reject(&volume);
            assert!(!lost.exists());
            fs::rename(backup, lost)?;
        }
        let marker = fs::read(volume.marker())?;
        fs::write(volume.marker(), reeflat_contract::ordered_id().unwrap())?;
        reject(&volume);
        fs::write(volume.marker(), marker)?;
        volume.open(Action::Init)?;
        assert_eq!(fs::read(volume.receipt())?, receipt);
        Ok(())
    }
    #[test]
    fn existing_requires_explicit_identity_and_binding() -> Result<()> {
        let area = tempfile::tempdir()?;
        let parent = area.path();
        let mut volume = Volume {
            path: parent.join("root"),
            settings: parent.join("config"),
            key: key(&parent.join("key"), 31)?,
            expected: None,
            workbench: true,
        };
        let generation = Root::open(&volume.path, Intent::Create, volume.key.clone())
            .map_err(|e| e.0)?
            .generation();
        ApplicationSettings::open(&volume.settings).map_err(|e| e.0)?;
        reject(&volume);
        volume.expected = Some(generation.space_id.clone());
        assert!(volume.open(Action::Init).is_err());
        volume.open(Action::Bind)?;
        assert_eq!(
            volume.open(Action::Serve)?.unwrap().generation(),
            generation
        );
        Ok(())
    }
}
