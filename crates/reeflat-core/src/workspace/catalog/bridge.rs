use super::*;
use std::sync::LazyLock;
static HOSTS: LazyLock<Mutex<BTreeMap<PathBuf, Weak<Host>>>> = LazyLock::new(Mutex::default);
impl Host {
    pub(super) fn connect(self: &Arc<Self>) -> Result<()> {
        let path = self.root.inner.lock().unwrap().path.canonicalize()?;
        let mut hosts = HOSTS.lock().unwrap();
        require(
            hosts.get(&path).is_none_or(|h| h.strong_count() == 0),
            CONFLICT,
        )?;
        hosts.insert(path, Arc::downgrade(self));
        Ok(())
    }
    pub(super) fn disconnect(&self) {
        HOSTS
            .lock()
            .unwrap()
            .retain(|_, host| !std::ptr::eq(host.as_ptr(), self))
    }
}
fn endpoint(path: &Path, frontend: &str) -> Result<Arc<Host>> {
    let path = path.canonicalize()?;
    let h = HOSTS
        .lock()
        .unwrap()
        .get(&path)
        .and_then(Weak::upgrade)
        .ok_or(UNAVAILABLE)?;
    require(
        h.options.frontend == frontend && !h.closed.load(Ordering::Acquire),
        DENIED,
    )?;
    Ok(h)
}
pub fn exchange(path: &Path, frontend: &str, packet: &[u8]) -> Result<Value> {
    let h = endpoint(path, frontend)?;
    let broker = h.directory.bind(
        None,
        Some(Arc::new(|d| {
            d.provider.is_empty() && d.operation_id.starts_with("platform.views.")
        })),
    );
    let response = broker.handle_frame(&Context::default(), packet);
    serde_json::to_value(response).map_err(|_| BAD)
}
pub fn suspend(path: &Path, frontend: &str) {
    if let Ok(h) = endpoint(path, frontend) {
        h.suspend_views()
    }
}
