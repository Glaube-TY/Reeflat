use super::*;
use std::io::Write;
#[cfg(windows)]
pub(super) fn device_lock(key: &str) -> Result<Box<dyn Send>> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle, RawHandle};
    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *mut std::ffi::c_void,
            owned: i32,
            name: *const u16,
        ) -> RawHandle;
    }
    let name = format!("Global\\ReeflatDevice-{key}\0")
        .encode_utf16()
        .collect::<Vec<_>>();
    let mutex = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    let status = std::io::Error::last_os_error().raw_os_error();
    require(!mutex.is_null(), IN_USE)?;
    let guard = unsafe { OwnedHandle::from_raw_handle(mutex) };
    require(status != Some(183), IN_USE)?;
    Ok(Box::new(guard))
}
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn device_lock(key: &str) -> Result<Box<dyn Send>> {
    #[cfg(target_os = "android")]
    use std::os::android::net::SocketAddrExt;
    #[cfg(target_os = "linux")]
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};
    let addr = SocketAddr::from_abstract_name(format!("reeflat-device-{key}").as_bytes())?;
    Ok(Box::new(
        UnixListener::bind_addr(&addr).map_err(|_| IN_USE)?,
    ))
}
#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
pub(super) fn device_lock(key: &str) -> Result<Box<dyn Send>> {
    Ok(Box::new(lock(
        &std::env::temp_dir().join(format!("reeflat-device-{key}")),
        false,
    )?))
}

pub(super) fn leaf(name: &str) -> bool {
    if name.is_empty()
        || name.encode_utf16().count() > 255
        || name.ends_with(['.', ' '])
        || name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c))
    {
        return false;
    }
    let base = name
        .split('.')
        .next()
        .unwrap()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !((base.starts_with("COM") || base.starts_with("LPT"))
        && base.chars().count() == 4
        && base.ends_with(|c| "123456789¹²³".contains(c)))
}
pub(super) fn present(path: &Path) -> Result<bool> {
    match path.symlink_metadata() {
        Ok(m) => {
            plain(&m)?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn plain(m: &fs::Metadata) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        require(m.file_attributes() & 0x400 == 0, UNSAFE)?;
    }
    require(m.is_dir() || m.is_file(), UNSAFE)
}
pub(super) fn device_parents_present(root: &Path, path: &Path) -> Result<bool> {
    let mut parent = root.to_owned();
    for part in path
        .parent()
        .ok_or(UNSAFE)?
        .strip_prefix(root)
        .map_err(|_| UNSAFE)?
        .components()
    {
        let std::path::Component::Normal(name) = part else {
            return Err(UNSAFE);
        };
        parent.push(name);
        match parent.symlink_metadata() {
            Ok(metadata) => {
                plain(&metadata)?;
                require(metadata.is_dir(), UNSAFE)?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(true)
}
pub(super) fn ancestry(path: &Path) -> Result<()> {
    require(
        path.is_absolute()
            && !path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
        UNSAFE,
    )?;
    for parent in path.ancestors().skip(1) {
        let m = parent.symlink_metadata().map_err(|_| UNSAFE)?;
        plain(&m)?;
        require(m.is_dir(), UNSAFE)?
    }
    Ok(())
}
pub(super) fn destination(path: &Path) -> Result<()> {
    ancestry(path)?;
    require(
        path.parent().is_some() && path.file_name().and_then(|s| s.to_str()).is_some_and(leaf),
        UNSAFE,
    )?;
    for parent in path.ancestors().skip(1) {
        require(!present(&parent.join("reeflat.json"))?, UNSAFE)?
    }
    #[cfg(windows)]
    for var in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Ok(root) = std::env::var(var) {
            require(
                !Path::new(&path.to_string_lossy().to_lowercase()).starts_with(root.to_lowercase()),
                UNSAFE,
            )?
        }
    }
    #[cfg(unix)]
    require(
        ![
            "/bin", "/boot", "/dev", "/sys", "/proc", "/etc", "/usr", "/sbin",
        ]
        .iter()
        .any(|prefix| path.starts_with(prefix)),
        UNSAFE,
    )?;
    Ok(())
}
#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub(super) struct Identity(u64, u64);
#[cfg(unix)]
pub(super) fn identity(file: &File) -> Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    require(m.is_dir() || m.nlink() == 1, UNSAFE)?;
    Ok(Identity(m.dev(), m.ino()))
}
#[cfg(windows)]
pub(super) fn identity(file: &File) -> Result<Identity> {
    use std::os::windows::io::AsRawHandle;
    #[repr(C)]
    #[derive(Default)]
    struct FileInfo {
        attributes: u32,
        times: [u32; 6],
        volume: u32,
        size: [u32; 2],
        links: u32,
        high: u32,
        low: u32,
    }
    unsafe extern "system" {
        fn GetFileInformationByHandle(
            file: std::os::windows::io::RawHandle,
            info: *mut FileInfo,
        ) -> i32;
    }
    let mut info = FileInfo::default();
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    require(
        ok != 0 && info.attributes & 0x400 == 0 && (info.attributes & 16 != 0 || info.links == 1),
        UNSAFE,
    )?;
    Ok(Identity(
        info.volume.into(),
        (u64::from(info.high) << 32) | u64::from(info.low),
    ))
}
pub(super) fn referenced(base: &Path, hash: &str, relative: &str) -> Result<PathBuf> {
    require(valid_digest(hash), UNSAFE)?;
    let parts = relative.split('/').collect::<Vec<_>>();
    require(
        match parts.as_slice() {
            [".platform", "attachments", name] => *name == hash,
            [owner, ".reeflat", "versions", object] => {
                reeflat_contract::schema::plugin_key(owner) && leaf(owner) && is_id(object)
            }
            _ => false,
        },
        UNSAFE,
    )?;
    Ok(base.join("files").join(relative))
}

pub(super) fn resolve_object(base: &Path, dest: PathBuf, hash: &str) -> Result<PathBuf> {
    let reference = dest.with_extension("ref");
    if !present(&dest)? && present(&reference)? {
        let relative = String::from_utf8(read(&reference, 512)?).map_err(|_| UNSAFE)?;
        let path = referenced(base, hash, &relative)?;
        if present(&path)? {
            return Ok(path);
        }
    }
    Ok(dest)
}

pub(super) fn open_file(path: &Path) -> Result<File> {
    ancestry(path)?;
    let m = path.symlink_metadata()?;
    plain(&m)?;
    require(m.is_file(), UNSAFE)?;
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    identity(&file)?;
    Ok(file)
}
pub(super) fn file_id(path: &Path) -> Result<Identity> {
    identity(&open_file(path)?)
}
pub(super) struct Pin {
    path: PathBuf,
    held: File,
}
impl Pin {
    pub(super) fn placement_key(&self, file: &Path) -> Result<String> {
        self.verify()?;
        let Identity(volume, directory) = identity(&self.held)?;
        let source = open_file(file)?;
        let Identity(device, index) = identity(&source)?;
        let modified = source
            .metadata()?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| CHANGED)?
            .as_nanos();
        Ok(format!(
            "{volume:x}:{directory:x}:{device:x}:{index:x}:{modified:x}"
        ))
    }
    fn open(path: &Path) -> Result<File> {
        ancestry(path)?;
        let m = path.symlink_metadata()?;
        plain(&m)?;
        require(m.is_dir(), UNSAFE)?;
        let mut opts = File::options();
        opts.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            opts.custom_flags(0x02200000).share_mode(3);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY);
        }
        Ok(opts.open(path)?)
    }
    pub(super) fn new(path: &Path) -> Result<Self> {
        let held = Self::open(path)?;
        identity(&held)?;
        Ok(Self {
            path: path.into(),
            held,
        })
    }
    pub(super) fn verify(&self) -> Result<()> {
        require(
            identity(&self.held)? == identity(&Self::open(&self.path)?)?,
            CHANGED,
        )
    }
    pub(super) fn sync(&self) -> Result<()> {
        self.verify()?;
        #[cfg(unix)]
        self.held.sync_all()?;
        Ok(())
    }
}
pub(super) fn read(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = open_file(path)?;
    let mut bytes = vec![];
    file.take(limit + 1).read_to_end(&mut bytes)?;
    require(bytes.len() as u64 <= limit, BAD)?;
    Ok(bytes)
}
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn rename_noreplace(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let existing = std::ffi::CString::new(from.as_os_str().as_bytes())?;
    let destination = std::ffi::CString::new(to.as_os_str().as_bytes())?;
    let result = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            existing.as_ptr(),
            libc::AT_FDCWD,
            destination.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
pub(super) fn move_private(source: &Path, target: &Path) -> Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    rename_noreplace(source, target)?;
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        unsafe extern "system" {
            fn MoveFileExW(existing: *const u16, destination: *const u16, flags: u32) -> i32;
        }
        let wide = |p: &Path| -> Result<Vec<u16>> {
            let dir = p.parent().ok_or(UNSAFE)?;
            let full = dir.canonicalize()?.join(p.file_name().ok_or(UNSAFE)?);
            Ok(full.as_os_str().encode_wide().chain([0]).collect())
        };
        let source = wide(source)?;
        let target = wide(target)?;
        if unsafe { MoveFileExW(source.as_ptr(), target.as_ptr(), 8) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "android", windows)))]
    {
        require(!present(target)?, CONFLICT)?;
        fs::rename(source, target)?;
    }
    Ok(())
}
pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let pin = Pin::new(path.parent().ok_or(UNSAFE)?)?;
    let mut file = File::create_new(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    pin.sync()
}
pub(super) fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    replace_checked(path, bytes, || Ok(()))
}
pub(super) fn replace_checked(
    path: &Path,
    bytes: &[u8],
    current: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path.parent().ok_or(UNSAFE)?;
    let pin = Pin::new(parent)?;
    if present(path)? {
        open_file(path)?;
    }
    let stage = parent.join(id()?);
    write_new(&stage, bytes)?;
    if let Err(error) = pin.verify().and_then(|_| current()) {
        let _ = fs::remove_file(&stage);
        return Err(error);
    }
    if let Err(e) = fs::rename(&stage, path) {
        let _ = fs::remove_file(stage);
        return Err(e.into());
    }
    pin.sync()
}
pub(super) fn lock(path: &Path, exclusive: bool) -> Result<File> {
    let exists = present(path)?;
    if exists {
        require(!exclusive, IN_USE)?;
        open_file(path)?;
    }
    let mut options = File::options();
    options.read(true).write(true).create_new(!exists);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x00200000).share_mode(3);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|_| IN_USE)?;
    require(identity(&file)? == file_id(path)?, UNSAFE)?;
    file.try_lock().map_err(|_| IN_USE)?;
    Ok(file)
}
pub(super) fn entries(path: &Path) -> Result<Vec<PathBuf>> {
    let pin = Pin::new(path)?;
    let mut paths = fs::read_dir(path)?
        .map(|e| e.map(|f| f.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    paths.sort();
    pin.verify()?;
    Ok(paths)
}
pub(super) struct Staging {
    pub path: PathBuf,
    identity: Identity,
    pub keep: bool,
}
impl Staging {
    pub(super) fn place_generation(&self, parent: &Path, g: &Generation) -> Result<Self> {
        require(
            is_id(&g.generation) && identity(&Pin::open(&self.path)?)? == self.identity,
            CHANGED,
        )?;
        let source = g.directory(&self.path);
        let path = g.directory(parent);
        let before = identity(&Pin::open(&source)?)?;
        require(!present(&path)?, CONFLICT)?;
        fs::rename(source, &path)?;
        require(identity(&Pin::open(&path)?)? == before, CHANGED)?;
        Ok(Self {
            path,
            identity: before,
            keep: false,
        })
    }
    pub fn new(parent: &Path) -> Result<Self> {
        let pin = Pin::new(parent)?;
        let path = parent.join(format!(".reeflat-{}", id()?));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        #[cfg(windows)]
        fs::create_dir(&path)?;
        pin.verify()?;
        let identity = identity(&Pin::open(&path)?)?;
        Ok(Self {
            path,
            identity,
            keep: false,
        })
    }
}
impl Drop for Staging {
    fn drop(&mut self) {
        if !self.keep
            && Pin::open(&self.path).and_then(|f| identity(&f)).ok() == Some(self.identity)
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
impl Pin {
    #[cfg(windows)]
    pub(super) fn directory_key(&self) -> Result<String> {
        use std::os::windows::{fs::MetadataExt, io::AsRawHandle};
        #[repr(C)]
        struct FileIdInfo {
            volume: u64,
            file_id: [u8; 16],
        }
        unsafe extern "system" {
            fn GetFileInformationByHandleEx(
                file: *mut std::ffi::c_void,
                class: u32,
                info: *mut FileIdInfo,
                size: u32,
            ) -> i32;
        }
        let mut info = FileIdInfo {
            volume: 0,
            file_id: [0; 16],
        };
        let result = unsafe {
            GetFileInformationByHandleEx(
                self.held.as_raw_handle(),
                18,
                &mut info,
                std::mem::size_of::<FileIdInfo>() as u32,
            )
        };
        require(result != 0, UNSAFE)?;
        let uuid = u128::from_be_bytes(info.file_id);
        Ok(format!(
            "{:016x}:{uuid:032x}:{:016x}",
            info.volume,
            self.held.metadata()?.creation_time()
        ))
    }
    #[cfg(not(windows))]
    pub(super) fn directory_key(&self) -> Result<String> {
        Err(Error("capability_unavailable"))
    }
}
