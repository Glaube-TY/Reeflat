use super::*;
use axum::{
    Json, Router,
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode as Code, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use reeflat_sync::Attempts;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Mutex, time::Instant};

#[derive(Default, Serialize, Deserialize)]
struct Queue {
    pending: BTreeMap<String, u64>,
    confirmed: Option<String>,
}
impl Native {
    fn queue<T>(&self, operation: impl FnOnce(&mut Queue) -> Result<T>) -> Result<T> {
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.home.join("approval.lock"))?;
        lock.lock()?;
        if text(self.home.join("state"))? != "new" {
            return Err("paired".into());
        }
        let path = self.home.join("requests");
        let mut current = if path.try_exists()? {
            if !path.symlink_metadata()?.is_file() || path.metadata()?.len() > 4096 {
                return Err("queue".into());
            }
            serde_json::from_slice::<Queue>(&fs::read(&path)?)?
        } else {
            Queue::default()
        };
        let original = serde_json::to_vec(&current)?;
        current
            .pending
            .retain(|_, until| *until > reeflat_contract::now_ms() as u64);
        if current
            .confirmed
            .as_ref()
            .is_some_and(|key| !current.pending.contains_key(key))
        {
            current.confirmed = None
        }
        let outcome = operation(&mut current)?;
        let next = serde_json::to_vec(&current)?;
        if original != next {
            replace(&path, &next)?
        }
        Ok(outcome)
    }
    pub(super) fn confirm(&self, number: &str) -> Result<()> {
        if number.is_empty() {
            return Ok(());
        }
        self.queue(|q| {
            if q.confirmed.is_some() || !q.pending.contains_key(number) {
                return Err("request".into());
            }
            q.confirmed = Some(number.into());
            Ok(())
        })
    }
}
struct Browser {
    origin: String,
    challenge: String,
    cookie: String,
    issued: Instant,
}
struct Setup {
    paths: Native,
    browsers: Mutex<BTreeMap<String, Browser>>,
    attempts: Mutex<Attempts>,
    done: AtomicBool,
}
fn valid(word: &str) -> bool {
    word.len() == 64 && word.bytes().all(|b| b.is_ascii_hexdigit())
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    action: String,
    challenge: String,
    #[serde(default)]
    number: String,
    #[serde(default)]
    password: String,
    #[serde(default)]
    confirm: String,
}
impl Setup {
    fn new(paths: Native) -> Result<Self> {
        paths.queue(|q| {
            *q = Queue::default();
            Ok(())
        })?;
        Ok(Self {
            paths,
            browsers: Mutex::default(),
            attempts: Mutex::default(),
            done: AtomicBool::new(false),
        })
    }
    fn submit(
        &self,
        origin: String,
        cookie: String,
        input: Request,
    ) -> std::result::Result<(Value, Option<String>), Code> {
        let fail = |_| Code::SERVICE_UNAVAILABLE;
        if !valid(&input.challenge) {
            return Err(Code::BAD_REQUEST);
        }
        let mut active = self
            .browsers
            .try_lock()
            .map_err(|_| Code::TOO_MANY_REQUESTS)?;
        active.retain(|_, item| item.issued.elapsed() < Duration::from_secs(300));
        if input.action == "new" {
            if active.len() >= 32 {
                return Err(Code::TOO_MANY_REQUESTS);
            }
            let number = nonce::<6>().map_err(fail)?.to_uppercase();
            let secret = nonce::<32>().map_err(fail)?;
            self.paths
                .queue(|q| {
                    if q.confirmed.is_some() || q.pending.contains_key(&number) {
                        return Err("pending".into());
                    }
                    q.pending
                        .insert(number.clone(), reeflat_contract::now_ms() as u64 + 300000);
                    Ok(())
                })
                .map_err(fail)?;
            active.insert(
                number.clone(),
                Browser {
                    origin,
                    challenge: input.challenge,
                    cookie: secret.clone(),
                    issued: Instant::now(),
                },
            );
            return Ok((json!({"number":number}), Some(secret)));
        }
        let browser = active.get(&input.number).ok_or(Code::GONE)?;
        if browser.origin != origin
            || browser.challenge != input.challenge
            || browser.cookie != cookie
        {
            return Err(Code::FORBIDDEN);
        }
        let ready = self
            .paths
            .queue(|q| {
                if !q.pending.contains_key(&input.number) {
                    return Err("expired".into());
                }
                let approved = q.confirmed.as_ref() == Some(&input.number);
                match input.action.as_str() {
                    "cancel" => {
                        q.pending.remove(&input.number);
                        if approved {
                            q.confirmed = None
                        }
                    }
                    "finish"
                        if approved
                            && input.password == input.confirm
                            && NativePassword::strong(&input.password) =>
                    {
                        *q = Queue::default()
                    }
                    "status" => (),
                    _ => return Err("refused".into()),
                }
                Ok(approved)
            })
            .map_err(|_| Code::CONFLICT)?;
        match input.action.as_str() {
            "cancel" => {
                active.remove(&input.number);
            }
            "finish" => {
                active.clear();
                self.paths
                    .initialize(&input.password, &input.number)
                    .map_err(fail)?;
                self.done.store(true, Ordering::Release);
            }
            _ => (),
        }
        Ok((json!({"ready":ready}), None))
    }
}
async fn submit(
    State(setup): State<Arc<Setup>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Request>,
) -> Response {
    let Some(origin) = setup
        .paths
        .origins
        .select(&headers)
        .filter(|_| headers.contains_key("origin"))
    else {
        return Code::FORBIDDEN.into_response();
    };
    if input.action == "new" && !setup.attempts.lock().unwrap().admit(peer.ip()) {
        return Code::TOO_MANY_REQUESTS.into_response();
    }
    let prefix = format!("rf_claim_{}=", input.number);
    let cookie = headers
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .split(';')
        .find_map(|v| v.trim().strip_prefix(&prefix))
        .unwrap_or_default()
        .to_owned();
    let origin = origin.to_owned();
    match tokio::task::spawn_blocking(move || setup.submit(origin, cookie, input)).await {
        Ok(Ok((reply, secret))) => {
            let value = format!(
                "rf_claim_{}={}; Max-Age=300; HttpOnly; SameSite=Strict; Path=/claim",
                reply["number"].as_str().unwrap_or_default(),
                secret.as_deref().unwrap_or("")
            );
            let mut response = Json(reply).into_response();
            if secret.is_some() {
                response
                    .headers_mut()
                    .insert(header::SET_COOKIE, value.parse().unwrap());
            }
            response
        }
        Ok(Err(code)) => code.into_response(),
        _ => Code::SERVICE_UNAVAILABLE.into_response(),
    }
}
pub(crate) async fn page() -> Response {
    ([(header::CACHE_CONTROL,"no-store"),(header::REFERRER_POLICY,"no-referrer"),(header::CONTENT_SECURITY_POLICY,"default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'")],Html(include_str!("access.html"))).into_response()
}
fn router(setup: Arc<Setup>) -> Router {
    let origins = setup.paths.origins.clone();
    Router::new()
        .route("/", get(page))
        .route("/claim", post(submit))
        .route("/favicon.ico", get(|| async { Code::NO_CONTENT }))
        .fallback(|| async { Code::FORBIDDEN })
        .layer(axum::extract::DefaultBodyLimit::max(16384))
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| {
                let allowed = origins.accepts_direct(request.headers())
                    && request.uri().authority().is_none()
                    && request.uri().query().is_none();
                async move {
                    if allowed {
                        next.run(request).await
                    } else {
                        Code::FORBIDDEN.into_response()
                    }
                }
            },
        ))
        .route("/health", get(|| async { r#"{"status":"unclaimed"}"# }))
        .with_state(setup)
}
pub(super) async fn listen(paths: Native) -> Result<()> {
    let socket = TcpListener::bind(paths.bind).await?;
    let setup = Arc::new(Setup::new(paths)?);
    axum::serve(
        socket,
        router(setup.clone()).into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        while !setup.done.load(Ordering::Acquire) && !STOP.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_millis(25)).await
        }
    })
    .await?;
    Ok(())
}

#[test]
fn single_browser_only_no_wizard_replay() -> Result<()> {
    let root = tempfile::tempdir()?;
    let paths = super::tests::fixture(root.path());
    paths.prepare()?;
    let setup = Setup::new(paths.clone())?;
    let challenge = nonce::<32>()?;
    let password = nonce::<20>()?;
    let call = |action: &str, number: &str, cookie: &str, origin: &str| {
        setup.submit(
            origin.to_owned(),
            cookie.into(),
            Request {
                action: action.into(),
                challenge: challenge.clone(),
                number: number.into(),
                password: password.clone(),
                confirm: password.clone(),
            },
        )
    };
    for scenario in ["cancel", "expire", "restart", "finish"] {
        let (reply, secret) = call("new", "", "", "here").unwrap();
        let id = reply["number"].as_str().unwrap();
        let cookie = secret.unwrap();
        assert!(paths.confirm("NO").is_err());
        assert!(call("finish", id, &cookie, "here").is_err());
        paths.confirm(id)?;
        assert!(paths.confirm(id).is_err());
        assert!(call("finish", id, &cookie, "other").is_err());
        assert!(call("finish", id, "", "here").is_err());
        match scenario {
            "restart" => {
                Setup::new(paths.clone())?;
            }
            "expire" => {
                paths.queue(|q| {
                    q.pending.insert(id.into(), 0);
                    Ok(())
                })?;
            }
            action => {
                call(action, id, &cookie, "here").unwrap();
            }
        }
        assert!(call("finish", id, &cookie, "here").is_err());
        assert!(paths.confirm(id).is_err());
    }
    assert!(paths.claimed()?);
    Ok(())
}
