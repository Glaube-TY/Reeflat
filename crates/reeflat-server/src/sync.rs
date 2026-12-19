use super::Hub;
use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, State},
    http::StatusCode,
    routing::{get, post, put},
};
use reeflat_contract::{Fault, SparseOp, sha256};
use reeflat_core::{
    blob::{BLOCK, Blob, BlockRequest, Transfer},
    replication::{Head, Segment},
};

pub fn routes() -> Router<Hub> {
    Router::new()
        .route("/head", get(head))
        .route(
            "/transfer",
            post(transfer).layer(DefaultBodyLimit::max(4096)),
        )
        .route("/cold", get(cold))
        .route("/segment/{peer}/{end}/{start}", get(segment))
        .route(
            "/push",
            post(push).layer(DefaultBodyLimit::max(BLOCK + 1024)),
        )
        .route("/objects/{digest}/{size}", get(offset))
        .route("/objects/{digest}/{size}/{start}", get(download))
        .route(
            "/objects/{digest}/{size}/{start}/{checksum}",
            put(upload).layer(DefaultBodyLimit::max(BLOCK)),
        )
}

async fn transfer(
    State(hub): State<Hub>,
    Json(request): Json<BlockRequest>,
) -> Result<Json<Transfer>, StatusCode> {
    blocking(move || {
        request
            .transfer(&hub.objects, reeflat_contract::now_ms())
            .map(Json)
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Fault> + Send + 'static,
) -> Result<T, StatusCode> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .map_err(|fault| match fault {
            Fault::Invalid => StatusCode::BAD_REQUEST,
            Fault::Integrity => StatusCode::UNPROCESSABLE_ENTITY,
            Fault::Conflict => StatusCode::CONFLICT,
            Fault::Busy => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        })
}

async fn head(State(hub): State<Hub>) -> Result<Json<Head>, StatusCode> {
    blocking(move || {
        hub.space
            .lock()
            .map_err(|_| Fault::Storage)?
            .head()
            .map(Json)
    })
    .await
}

async fn cold(state: State<Hub>) -> Result<Json<Head>, StatusCode> {
    let result = head(state).await?;
    println!(
        "cold-request peer={} watermark={}",
        result.peer, result.watermark
    );
    Ok(result)
}

async fn segment(
    State(hub): State<Hub>,
    Path((peer, end, start)): Path<(String, u64, u64)>,
) -> Result<Json<Segment>, StatusCode> {
    blocking(move || {
        hub.space
            .lock()
            .map_err(|_| Fault::Storage)?
            .segment(
                Head {
                    peer,
                    watermark: end,
                },
                start,
            )
            .map(Json)
    })
    .await
}

async fn push(
    State(hub): State<Hub>,
    Json(ops): Json<Vec<SparseOp>>,
) -> Result<Json<Head>, StatusCode> {
    blocking(move || {
        let (head, timing) = hub.publisher.submit(ops)?;
        println!("published watermark={} {timing:?}", head.watermark);
        let _ = hub.changes.send(());
        Ok(Json(head))
    })
    .await
}

async fn offset(
    State(hub): State<Hub>,
    Path((digest, size)): Path<(String, u64)>,
) -> Result<Json<u64>, StatusCode> {
    blocking(move || hub.objects.offset(&Blob { digest, size }).map(Json)).await
}

async fn download(
    State(hub): State<Hub>,
    Path((digest, size, start)): Path<(String, u64, u64)>,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    blocking(move || {
        let bytes = hub.objects.block(&Blob { digest, size }, start)?;
        Ok(([("x-block-sha256", sha256(bytes.as_slice())?)], bytes))
    })
    .await
}

async fn upload(
    State(hub): State<Hub>,
    Path((digest, size, start, checksum)): Path<(String, u64, u64, String)>,
    bytes: Bytes,
) -> Result<Json<u64>, StatusCode> {
    blocking(move || {
        hub.objects
            .append(&Blob { digest, size }, start, &bytes, &checksum)
            .map(Json)
    })
    .await
}
