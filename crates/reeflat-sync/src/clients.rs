use super::gateway::Server;
use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) const HEADER: &str = "x-reeflat-view-client";
pub(crate) struct Lease {
    pub owner: String,
    mobile: bool,
    pub id: String,
    touched: Instant,
    pub extension_ticket: Option<(String, Instant)>,
}
const LIFETIME: Duration = Duration::from_secs(300);
impl Server {
    pub(crate) fn client(self: &Arc<Self>, owner: &str, mobile: bool) -> Response {
        let mut leases = self.clients.lock().unwrap();
        if leases.len() >= 128 {
            return super::gateway::busy("1");
        }
        let mut random = [0u8; 32];
        let Ok(id) = reeflat_contract::ordered_id() else {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        };
        if getrandom::fill(&mut random).is_err() {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let token = reeflat_contract::sha256(random.as_slice()).unwrap();
        leases.insert(
            token.clone(),
            Lease {
                owner: owner.into(),
                mobile,
                id,
                touched: Instant::now(),
                extension_ticket: None,
            },
        );
        let weak = Arc::downgrade(self);
        let key = token.clone();
        tokio::spawn(async move {
            let mut delay = LIFETIME;
            loop {
                tokio::time::sleep(delay).await;
                let Some(service) = weak.upgrade() else {
                    return;
                };
                let mut active = service.clients.lock().unwrap();
                let Some(lease) = active.get(&key) else {
                    return;
                };
                let Some(remaining) = LIFETIME.checked_sub(lease.touched.elapsed()) else {
                    let retired = active.remove(&key).unwrap();
                    drop(active);
                    service.release(&retired.id);
                    return;
                };
                delay = remaining;
            }
        });
        (StatusCode::NO_CONTENT, [(HEADER, token)]).into_response()
    }
    pub(crate) fn release(&self, id: &str) {
        if let Some(host) = &self.config.host {
            host.close_view_client(id)
        }
    }
    pub(crate) fn retire(&self, owner: &str, key: Option<&str>) {
        self.clients.lock().unwrap().retain(|token, lease| {
            if lease.owner == owner && key.is_none_or(|k| k == token) {
                self.release(&lease.id);
                false
            } else {
                true
            }
        })
    }
    pub(crate) fn bind_client(&self, owner: &str, key: &str) -> Option<(String, bool)> {
        let mut active = self.clients.lock().unwrap();
        let lease = active.get_mut(key)?;
        if lease.owner != owner || lease.touched.elapsed() >= LIFETIME {
            return None;
        }
        lease.touched = Instant::now();
        Some((lease.id.clone(), lease.mobile))
    }
}
pub(crate) struct Active(pub Arc<Server>, pub String, pub String);
impl Drop for Active {
    fn drop(&mut self) {
        if !self.0.clients.lock().unwrap().contains_key(&self.1) {
            self.0.release(&self.2)
        }
    }
}
