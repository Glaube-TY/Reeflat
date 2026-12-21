use super::*;
use crate::public::failure;

fn error(reply: Value) -> Response {
    let status = match reply["code"].as_str().unwrap_or_default() {
        "unauthorized" | "unauthenticated" => 401,
        "forbidden" => 403,
        "invalid_argument" => 400,
        "body_too_large" => 413,
        "busy" | "plugin_busy" | "limit_exceeded" | "rate_limited" => 429,
        _ => 503,
    };
    let mut response = (StatusCode::from_u16(status).unwrap(), Json(reply)).into_response();
    if status == 429 {
        response
            .headers_mut()
            .insert(header::RETRY_AFTER, header::HeaderValue::from_static("2"));
    }
    response
}
pub(super) fn invalid() -> Response {
    error(failure("invalid_argument"))
}
async fn poll(server: &Arc<Server>, owner: &str, req: &Value) -> Value {
    let host = server.config.host.clone().unwrap();
    let mut ctx = server.stop.child();
    ctx.browser_session = true;
    ctx.browser_desktop = true;
    ctx.transport = "http".into();
    let input = req.clone();
    let reply = tokio::task::spawn_blocking(move || {
        call(&host.api(), &ctx, "platform.agent.run.events", &input)
    })
    .await
    .unwrap_or_else(|_| failure("unavailable"));
    if !server.authenticated(owner) {
        return failure("unauthorized");
    }
    reply
}
pub(super) async fn start(
    server: Arc<Server>,
    owner: String,
    raw: &[u8],
    slot: OwnedSemaphorePermit,
) -> Response {
    let Ok(mut input) = wire::decode_value(raw) else {
        return invalid();
    };
    if input.as_object().map(|m| m.len()) != Some(2)
        || input["runId"].as_str().is_none_or(str::is_empty)
        || input["afterSeq"].as_i64().is_none()
    {
        return invalid();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
    let Ok(mut reply) = tokio::time::timeout_at(deadline, poll(&server, &owner, &input)).await
    else {
        return reject(503);
    };
    if reply["ok"] != true {
        return error(reply);
    }
    let (tx, rx) = mpsc::channel::<io::Result<Bytes>>(2);
    tokio::spawn(async move {
        let _slot = slot;
        let mut last = None;
        let mut ticks = tokio::time::interval(Duration::from_millis(240));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        ticks.tick().await;
        let stream = async {
            loop {
                if server.stop.cancelled() || tx.is_closed() {
                    break;
                }
                let result = &reply["result"];
                let snapshot = &result["snapshot"];
                let seq = snapshot["sequence"].as_i64();
                let terminal = snapshot["state"] != "running";
                let frame =
                    if reply["ok"] != true || seq.is_none() || !snapshot["state"].is_string() {
                        Some("event: closed\ndata: {\"state\":\"unavailable\"}\n\n".to_string())
                    } else if last.is_none() || seq > input["afterSeq"].as_i64() || terminal {
                        input["afterSeq"] = snapshot["sequence"].clone();
                        Some(format!("event: run\ndata: {result}\n\n"))
                    } else if last.is_some_and(|t: Instant| t.elapsed() >= Duration::from_secs(10))
                    {
                        Some(": heartbeat\n\n".to_string())
                    } else {
                        None
                    };
                if let Some(frame) = frame {
                    if !matches!(
                        tokio::time::timeout(
                            Duration::from_secs(5),
                            tx.send(Ok(Bytes::from(frame)))
                        )
                        .await,
                        Ok(Ok(()))
                    ) {
                        break;
                    }
                    last = Some(Instant::now());
                }
                if terminal || reply["ok"] != true || seq.is_none() {
                    break;
                }
                ticks.tick().await;
                reply = poll(&server, &owner, &input).await;
            }
        };
        let _ = tokio::time::timeout_at(deadline, stream).await;
    });
    (
        [
            (header::CONTENT_TYPE, "text/event-stream"),
            (header::CACHE_CONTROL, "no-store"),
            (header::HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Body::from_stream(ReceiverStream::new(rx)),
    )
        .into_response()
}
