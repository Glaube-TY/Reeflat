use serde_json::Value;
use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::http::{header, Response, StatusCode};
use uuid::Uuid;

pub const ORIGIN: &str = "http://reeflat-view.localhost";
const DOCUMENT_LIMIT: usize = 8 * 1024 * 1024;
const LEASE_LIMIT: usize = 256;
const DOCUMENTS_LIMIT: usize = 4;
const POLICY: &str = "sandbox allow-scripts; default-src 'none'; script-src data: 'unsafe-inline'; style-src data: 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-src 'none'; object-src 'none'; worker-src 'none'; frame-ancestors http://tauri.localhost";

#[derive(Default)]
pub struct Views(Mutex<Sessions>);

#[derive(Default)]
struct Sessions {
    leases: HashMap<String, Lease>,
    documents: HashMap<Uuid, Document>,
}

struct Lease {
    generation: u64,
    external: bool,
}

pub struct Document {
    pub surface: String,
    pub generation: u64,
    pub html: String,
    expires: Instant,
}

impl Views {
    pub fn register(&self, description: &Value) -> bool {
        let (Some(surface), Some(generation)) = (
            description["surfaceId"].as_str(),
            description["generation"].as_u64(),
        ) else {
            return false;
        };
        if Uuid::parse_str(surface).is_err() || generation == 0 {
            return false;
        }
        let mut state = self.0.lock().unwrap();
        if state.leases.len() >= LEASE_LIMIT || state.leases.contains_key(surface) {
            return false;
        }
        state.leases.insert(
            surface.to_owned(),
            Lease {
                generation,
                external: description["kind"] == "web" && description["trustedBuiltin"] == false,
            },
        );
        true
    }

    pub fn valid(&self, surface: &str, generation: u64) -> bool {
        self.0
            .lock()
            .unwrap()
            .leases
            .get(surface)
            .is_some_and(|lease| lease.generation == generation)
    }

    pub fn revoke(&self, surface: &str) {
        let mut state = self.0.lock().unwrap();
        state.leases.remove(surface);
        state
            .documents
            .retain(|_, document| document.surface != surface);
    }

    pub fn surfaces(&self) -> Vec<String> {
        self.0.lock().unwrap().leases.keys().cloned().collect()
    }

    pub fn clear(&self) {
        *self.0.lock().unwrap() = Sessions::default();
    }

    pub fn prepare(&self, surface: &str, generation: u64, html: &str) -> Option<String> {
        if html.is_empty() || html.len() > DOCUMENT_LIMIT {
            return None;
        }
        let mut state = self.0.lock().unwrap();
        if !state
            .leases
            .get(surface)
            .is_some_and(|lease| lease.external && lease.generation == generation)
        {
            return None;
        }
        let now = Instant::now();
        state
            .documents
            .retain(|_, document| document.expires > now && document.surface != surface);
        if state.documents.len() >= DOCUMENTS_LIMIT {
            return None;
        }
        let ticket = Uuid::new_v4();
        state.documents.insert(
            ticket,
            Document {
                surface: surface.to_owned(),
                generation,
                html: html.to_owned(),
                expires: now + Duration::from_secs(12),
            },
        );
        Some(format!("{ORIGIN}/{ticket}"))
    }

    pub fn take(&self, ticket: Uuid) -> Option<Document> {
        let mut state = self.0.lock().unwrap();
        let document = state.documents.remove(&ticket)?;
        if Instant::now() >= document.expires
            || !state
                .leases
                .get(&document.surface)
                .is_some_and(|lease| lease.external && lease.generation == document.generation)
        {
            return None;
        }
        Some(document)
    }
}

pub fn response(document: Option<Document>) -> Response<Vec<u8>> {
    let (status, body) = match document {
        Some(document) => (StatusCode::OK, document.html.into_bytes()),
        None => (StatusCode::NOT_FOUND, Vec::new()),
    };
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/html;charset=utf-8")
        .header(header::CONTENT_SECURITY_POLICY, POLICY)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(header::REFERRER_POLICY, "no-referrer")
        .body(body)
        .unwrap()
}
