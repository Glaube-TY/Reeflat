use super::{Arc, Gateway, Host};
use reeflat_contract::broker::Context;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
#[derive(Clone, Default)]
pub struct BindingStatus(
    Arc<std::sync::Mutex<std::collections::BTreeMap<&'static str, serde_json::Value>>>,
);
impl BindingStatus {
    pub fn snapshot(&self) -> serde_json::Value {
        json!(*self.0.lock().unwrap())
    }
    pub(crate) fn set(&self, key: &'static str, value: serde_json::Value) {
        self.0.lock().unwrap().insert(key, value);
    }
}
pub struct Listener {
    pub bindings: BindingStatus,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl Listener {
    pub fn shutdown(mut self) {
        self.finish()
    }
    fn finish(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.finish()
    }
}
pub fn listen_local(host: Arc<Host>) -> Listener {
    let stop = Arc::new(AtomicBool::default());
    let shutdown = stop.clone();
    let bindings = BindingStatus::default();
    let status = bindings.clone();
    let worker = std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async move {
            #[cfg(windows)]
            let wake = Arc::new(tokio::sync::Notify::new());
            #[cfg(windows)]
            {
                let changed = wake.clone();
                host.on_listener_change(Arc::new(move || changed.notify_one()));
            }
            #[cfg(windows)]
            let remote = tokio::spawn(crate::remote::serve(
                wake.clone(),
                host.clone(),
                shutdown.clone(),
                status.clone(),
            ));
            let read = || {
                crate::public::call(
                    &host.api(),
                    &Context::default(),
                    "platform.local-api.read",
                    &json!({}),
                )["result"]
                    .take()
            };
            while !shutdown.load(Ordering::Acquire) {
                let config = read();
                if config["enabled"] == true
                    && let Some(port) = config["port"].as_u64()
                    && let Ok(socket) =
                        tokio::net::TcpListener::bind(("127.0.0.1", port as u16)).await
                {
                    status.set(
                        "local",
                        json!({"url":format!("http://127.0.0.1:{port}"),"port":port}),
                    );
                    let stop = Context::default();
                    let gateway = Gateway {
                        host: Some(host.clone()),
                        hub: None,
                        bearer: config["token"].as_str().unwrap_or_default().into(),
                        password: String::new(),
                        origin: format!("http://127.0.0.1:{port}"),
                        api_enabled: true,
                        hub_enabled: false,
                    };
                    let changed = shutdown.clone();
                    let closing = status.clone();
                    let current = host.clone();
                    let _ = axum::serve(socket, gateway.mount(stop.clone(), true))
                        .with_graceful_shutdown(async move {
                            while !changed.load(Ordering::Acquire) {
                                tokio::time::sleep(Duration::from_millis(250)).await;
                                if crate::public::call(
                                    &current.api(),
                                    &Context::default(),
                                    "platform.local-api.read",
                                    &json!({}),
                                )["result"]
                                    != config
                                {
                                    break;
                                }
                            }
                            closing.set("local", json!(null));
                            stop.cancel();
                        })
                        .await;
                } else {
                    status.set(
                        "local",
                        if config["enabled"] == true {
                            json!({"error":"port_unavailable","port":config["port"]})
                        } else {
                            json!(null)
                        },
                    );
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            #[cfg(windows)]
            {
                wake.notify_one();
                let _ = remote.await;
            }
        });
    });
    Listener {
        stop,
        bindings,
        worker: Some(worker),
    }
}
