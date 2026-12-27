use super::{Gateway, Host, Secure};
use reeflat_contract::broker::Context;
use reeflat_core::workspace::sync::SyncHub;
use serde_json::{Value, json};
use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;

fn private_address(peer: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket
        .connect((peer.unwrap_or(Ipv4Addr::new(192, 0, 2, 1)), 9))
        .ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if ip.is_private() || ip.is_link_local() => Some(ip),
        _ => None,
    }
}
fn network(host: &Host) -> Value {
    crate::public::call(
        &host.api(),
        &Context::default(),
        "platform.local-api.read",
        &json!({}),
    )["result"]
        .take()
}
fn unchanged(host: &Host, config: &Value, hub: Option<&Arc<SyncHub>>, address: Ipv4Addr) -> bool {
    let peer = if host.replication_mounted() {
        host.hub_route_peer()
    } else {
        None
    };
    if private_address(peer) != Some(address) || network(host) != *config {
        return false;
    }
    if !host.replication_mounted() {
        return hub.is_none() && (config["remoteEnabled"] == true || host.preparing_hub());
    }
    match (hub, host.authority().ok().flatten()) {
        (None, None) => config["remoteEnabled"] == true || host.hub_candidate(),
        (Some(active), Some(current)) => Arc::ptr_eq(active, &current),
        _ => false,
    }
}
pub(super) async fn serve(
    wake: Arc<tokio::sync::Notify>,
    host: Arc<Host>,
    shutdown: Arc<AtomicBool>,
    status: crate::BindingStatus,
) {
    while !shutdown.load(Ordering::Acquire) {
        let mounted = host.replication_mounted();
        host.set_hub_address(String::new());
        status.set("remote", json!(null));
        let config = network(&host);
        let remote = config["remoteEnabled"] == true;
        if !remote && !mounted && !host.preparing_hub() {
            wake.notified().await;
            continue;
        }
        tokio::select! {
            _=tokio::time::sleep(Duration::from_secs(1))=>{},
            _=wake.notified()=>continue,
        }
        let hub = if mounted {
            host.authority().ok().flatten()
        } else {
            None
        };
        if !remote && hub.is_none() && !host.hub_candidate() && !host.preparing_hub() {
            continue;
        }
        let peer = if mounted { host.hub_route_peer() } else { None };
        let Some(address) = private_address(peer) else {
            status.set("remote", json!({"error":"network_unavailable"}));
            continue;
        };
        let Some(port) = config["port"].as_u64().and_then(|p| u16::try_from(p).ok()) else {
            continue;
        };
        let Ok(socket) = TcpListener::bind((address, port)).await else {
            status.set("remote", json!({"error":"port_unavailable","port":port}));
            continue;
        };
        let Ok(tls) = host.listener_config(address) else {
            status.set("remote", json!({"error":"tls_unavailable","port":port}));
            continue;
        };
        host.set_hub_address(format!("https://{address}:{port}"));
        let stop = Context::default();
        let router = Gateway {
            host: Some(host.clone()),
            hub: hub.clone(),
            bearer: config["token"].as_str().unwrap_or_default().into(),
            password: String::new(),
            origin: format!("https://{address}:{port}"),
            api_enabled: remote,
            hub_enabled: hub.is_some(),
        }
        .routes(stop.clone());
        status.set(
            "remote",
            json!({"url":format!("https://{address}:{port}"),"port":port,"api":remote}),
        );
        let closing = status.clone();
        let closed = shutdown.clone();
        let current = host.clone();
        let _ = axum::serve(Secure(socket, TlsAcceptor::from(Arc::new(tls))), router)
            .with_graceful_shutdown(async move {
                while !closed.load(Ordering::Acquire)
                    && unchanged(&current, &config, hub.as_ref(), address)
                {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                closing.set("remote", json!(null));
                stop.cancel();
            })
            .await;
    }
}
