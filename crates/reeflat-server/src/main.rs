mod sync;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{
        Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::{get, post},
};
use reeflat_contract::{APP_VERSION, Fault, Receipt, Request as Command};
use reeflat_core::Space;
use serde_json::Value;
use std::{
    convert::Infallible,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::broadcast;
use tokio_stream::{Stream, StreamExt, wrappers::BroadcastStream};
use tower_http::services::ServeDir;

#[derive(Clone)]
struct Hub {
    space: Arc<Mutex<Space>>,
    publisher: reeflat_core::replication::Publisher,
    objects: reeflat_core::blob::Objects,
    changes: broadcast::Sender<()>,
    directory: PathBuf,
}

async fn workbench(
    State(hub): State<Hub>,
    Json(command): Json<Value>,
) -> Json<Result<Value, Fault>> {
    Json(
        tokio::task::spawn_blocking(move || {
            hub.space
                .lock()
                .map_err(|_| Fault::Storage)?
                .workbench(&command.to_string())
        })
        .await
        .unwrap_or(Err(Fault::Storage)),
    )
}

async fn extension(
    State(hub): State<Hub>,
    packet: axum::body::Bytes,
) -> Result<Json<Value>, StatusCode> {
    tokio::task::spawn_blocking(move || {
        reeflat_core::workspace::catalog::exchange(&hub.directory, "web", &packet)
            .map(Json)
            .map_err(|_| StatusCode::NOT_FOUND)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
}

async fn authorize(
    State(token): State<String>,
    request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let supplied = request
        .headers()
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "));
    if supplied != Some(token.as_str()) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

async fn execute(
    State(hub): State<Hub>,
    Json(command): Json<Command>,
) -> Json<Result<Receipt, Fault>> {
    let writes = matches!(command, Command::Record { .. });
    let result = tokio::task::spawn_blocking(move || {
        let receipt = hub
            .space
            .lock()
            .map_err(|_| Fault::Storage)?
            .execute(command)?;
        if writes {
            let _ = hub.changes.send(());
        }
        Ok(receipt)
    })
    .await
    .unwrap_or(Err(Fault::Storage));
    Json(result)
}

async fn events(State(hub): State<Hub>) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = BroadcastStream::new(hub.changes.subscribe())
        .map(|_| Ok(Event::default().event("refresh").data("reading")));
    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn routes(space: Space, directory: PathBuf, web: PathBuf, token: String) -> Router {
    let objects = space.objects().expect("object directory");
    let space = Arc::new(Mutex::new(space));
    let hub = Hub {
        publisher: reeflat_core::replication::Publisher::start(
            space.clone(),
            std::time::Duration::from_millis(20),
        ),
        objects,
        space,
        changes: broadcast::channel(16).0,
        directory,
    };
    let protected = Router::new()
        .route("/reading", post(execute))
        .route("/workbench", post(workbench))
        .route("/events", get(events))
        .layer(DefaultBodyLimit::max(4096))
        .route(
            "/extension",
            post(extension).layer(DefaultBodyLimit::max(reeflat_contract::wire::FRAME)),
        )
        .nest("/sync/0.0.1", sync::routes())
        .route_layer(middleware::from_fn_with_state(token, authorize))
        .with_state(hub);
    Router::new()
        .route("/health", get(|| async { APP_VERSION }))
        .route(
            "/favicon.ico",
            get(|| async {
                (
                    [("content-type", "image/svg+xml")],
                    include_str!("../../../apps/ui/icons/reeflat-bookmark.svg"),
                )
            }),
        )
        .nest("/api", protected)
        .fallback_service(ServeDir::new(web))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let token = std::env::var("REEFLAT_TOKEN")?;
    if token.len() < 24 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err("Invalid demo token".into());
    }
    let web = PathBuf::from(std::env::var("REEFLAT_WEB")?).canonicalize()?;
    if !web.join("index.html").is_file() {
        return Err("Missing web entry".into());
    }
    let directory = PathBuf::from(std::env::var("REEFLAT_SPACE")?);
    std::fs::create_dir_all(&directory)?;
    let directory = directory.canonicalize()?;
    if directory.starts_with(&web) || web.starts_with(&directory) {
        return Err("Separate web assets and space".into());
    }
    let space = Space::open(&directory).map_err(|fault| format!("Open space: {fault:?}"))?;
    let address = std::env::var("REEFLAT_BIND").unwrap_or_else(|_| "127.0.0.1:8080".into());
    let listener = tokio::net::TcpListener::bind(address).await?;
    println!("Listening on {}", listener.local_addr()?);
    axum::serve(listener, routes(space, directory, web, token)).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use serde_json::json;
    use tower::ServiceExt;

    #[tokio::test]
    async fn sync_retries_do_not_advance_the_snapshot() {
        let root = tempfile::tempdir().unwrap();
        let mut space = Space::open(root.path()).unwrap();
        let edit = space
            .edit("note", "title", "text", None, Some("entry".into()))
            .unwrap();
        let peer = space.head().unwrap().peer;
        let api = routes(
            space,
            root.path().to_owned(),
            root.path().join("web"),
            "demo".into(),
        );
        for attempt in 0..2 {
            let response = api
                .clone()
                .oneshot(
                    Request::post("/api/sync/0.0.1/push")
                        .header("authorization", "Bearer demo")
                        .header("content-type", "application/json")
                        .body(Body::from(json!([edit]).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), 200, "attempt {attempt}");
            let bytes = to_bytes(response.into_body(), 1024).await.unwrap();
            assert_eq!(
                serde_json::from_slice::<Value>(&bytes).unwrap(),
                json!({"peer":peer,"watermark":1})
            );
        }
        let page = api
            .oneshot(
                Request::get(format!("/api/sync/0.0.1/segment/{peer}/1/0"))
                    .header("authorization", "Bearer demo")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(page.status(), 200);
        let bytes = to_bytes(page.into_body(), 4096).await.unwrap();
        let segment: reeflat_core::replication::Segment = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(segment.verify(&segment.head, 0), Ok(1));
        assert_eq!(segment.ops, vec![edit]);
    }

    #[tokio::test]
    async fn authenticated_roundtrip_and_web() {
        let root = tempfile::tempdir().unwrap();
        let web = root.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "entry").unwrap();
        let api = routes(
            Space::open(&root.path().join("db")).unwrap(),
            root.path().join("db"),
            web,
            "demo".into(),
        );
        for (path, expected) in [("/", "entry"), ("/health", APP_VERSION)] {
            let response = api
                .clone()
                .oneshot(Request::get(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), 200);
            assert_eq!(
                to_bytes(response.into_body(), 1024).await.unwrap(),
                expected
            );
        }
        for request in [
            Request::post("/api/extension"),
            Request::get("/api/sync/0.0.1/head"),
            Request::get("/api/sync/0.0.1/cold"),
            Request::post("/api/sync/0.0.1/push"),
            Request::post("/api/workbench"),
        ] {
            let response = api
                .clone()
                .oneshot(request.body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), 401);
        }
        for (size, status) in [
            (reeflat_contract::wire::FRAME, 404),
            (reeflat_contract::wire::FRAME + 1, 413),
        ] {
            let packet = Request::post("/api/extension")
                .header("authorization", "Bearer demo")
                .body(Body::from(vec![b' '; size]))
                .unwrap();
            assert_eq!(api.clone().oneshot(packet).await.unwrap().status(), status);
        }
        let mut stream = api
            .clone()
            .oneshot(
                Request::get("/api/events")
                    .header("authorization", "Bearer demo")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .into_body()
            .into_data_stream();
        for (auth, body, status) in [
            ("wrong", "{}", 401),
            (
                "demo",
                r#"{"op":"record","reading":{"id":"entry","day":"2026-12-19","title":"书","minutes":30}}"#,
                200,
            ),
            ("demo", r#"{"op":"week","end":"2026-12-19"}"#, 200),
        ] {
            let request = Request::post("/api/reading")
                .header("authorization", format!("Bearer {auth}"))
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap();
            let response = api.clone().oneshot(request).await.unwrap();
            assert_eq!(response.status(), status);
            if status == 200 {
                assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
                let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
                assert!(
                    std::str::from_utf8(&bytes)
                        .unwrap()
                        .contains(r#""title":"书""#)
                );
            }
        }
        let event = tokio::time::timeout(std::time::Duration::from_secs(2), stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert!(
            std::str::from_utf8(&event)
                .unwrap()
                .contains("event: refresh")
        );
    }
}
