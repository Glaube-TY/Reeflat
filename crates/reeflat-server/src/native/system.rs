use super::*;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, PermissionsExt},
};

fn no_acl(path: &Path) -> Result<()> {
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    for key in [c"system.posix_acl_access", c"system.posix_acl_default"] {
        if unsafe { libc::lgetxattr(name.as_ptr(), key.as_ptr(), std::ptr::null_mut(), 0) } >= 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ENODATA)
        {
            return Err("acl".into());
        }
    }
    Ok(())
}
fn private(path: &Path, uid: u32) -> Result<()> {
    let mut pending = vec![path.to_owned()];
    while let Some(current) = pending.pop() {
        let info = current.symlink_metadata()?;
        if info.uid() != uid || info.mode() & 0o7077 != 0 {
            return Err("owner".into());
        }
        no_acl(&current)?;
        if info.is_dir() && info.mode() & 0o777 == 0o700 {
            for child in current.read_dir()? {
                pending.push(child?.path())
            }
        } else if info.is_file() && info.nlink() == 1 {
            match info.mode() & 0o777 {
                0o600 | 0o400 => (),
                0o700 => fs::set_permissions(current, fs::Permissions::from_mode(0o600))?,
                _ => return Err("mode".into()),
            }
        } else {
            return Err("unsafe".into());
        }
    }
    Ok(())
}
fn interfaces() -> Result<Vec<Ipv4Addr>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err("interfaces".into());
    }
    let mut local = vec![];
    let mut current = head;
    while !current.is_null() {
        let item = unsafe { &*current };
        let address = item.ifa_addr;
        let name = unsafe { std::ffi::CStr::from_ptr(item.ifa_name) }.to_string_lossy();
        if !address.is_null()
            && unsafe { (*address).sa_family } == libc::AF_INET as u16
            && item.ifa_flags & libc::IFF_UP as u32 != 0
            && !["docker", "br-", "veth", "tun", "tailscale", "wg", "virbr"]
                .iter()
                .any(|prefix| name.starts_with(prefix))
        {
            let ip = unsafe { (*address.cast::<libc::sockaddr_in>()).sin_addr.s_addr };
            local.push(Ipv4Addr::from(ip.to_ne_bytes()))
        }
        current = item.ifa_next;
    }
    unsafe { libc::freeifaddrs(head) };
    Ok(local)
}
impl Native {
    pub(super) fn read(check: bool) -> Result<Self> {
        let uid = unsafe { libc::geteuid() };
        let id = env::var("TRIM_APPNAME")?;
        if !matches!(id.as_str(), "reeflatdev" | "reeflat")
            || uid == 0
            || env::var("TRIM_UID")? != uid.to_string()
            || env::var("TRIM_RUN_UID")? != uid.to_string()
        {
            return Err("package".into());
        }
        let directory = |key: &str, kind: &str| -> Result<PathBuf> {
            let path = PathBuf::from(env::var(key)?);
            let base = path
                .parent()
                .and_then(Path::parent)
                .and_then(Path::to_str)
                .and_then(|s| s.strip_prefix("/vol"))
                .ok_or("volume")?;
            if base.is_empty()
                || !base.bytes().all(|c| c.is_ascii_digit())
                || path != PathBuf::from(format!("/vol{base}/@app{kind}/{id}"))
                || path.canonicalize()? != path
                || path.metadata()?.uid() != uid
                || !path.is_dir()
            {
                return Err("package".into());
            }
            Ok(path)
        };
        let package = directory("TRIM_APPDEST", "center")?;
        if env::current_exe()? != package.join("reeflat-server") {
            return Err("executable".into());
        }
        let config = directory("TRIM_PKGETC", "conf")?.join("reeflat");
        let store = directory("TRIM_PKGVAR", "data")?.join("reeflat");
        let home = directory("TRIM_PKGHOME", "home")?.join("reeflat");
        for path in [&config, &store, &home] {
            match path.symlink_metadata() {
                Ok(m) if !m.is_dir() || m.uid() != uid || m.mode() & 0o7777 != 0o700 => {
                    return Err("directory".into());
                }
                Ok(_) if check => private(path, uid)?,
                Ok(_) => no_acl(path)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        let port = env::var("TRIM_SERVICE_PORT")?.parse::<u16>()?;
        if env::var("wizard_port")? != port.to_string() || env::var("wizard_access")? != "lan" {
            return Err("settings".into());
        }
        let (origins, hub_address) = Self::addresses(port, interfaces()?)?;
        Ok(Self {
            config,
            store,
            home,
            bind: ([0, 0, 0, 0], port).into(),
            origins,
            hub_address,
            web: package.join("web"),
        })
    }
}
