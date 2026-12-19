use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
};

pub struct Server {
    pub origin: String,
    worker: thread::JoinHandle<()>,
}

impl Server {
    pub fn start(replies: Vec<(&'static str, u16, Vec<u8>)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            for (route, status, bytes) in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = BufReader::new(&stream);
                let mut first = String::new();
                request.read_line(&mut first).unwrap();
                assert_eq!(first.trim(), format!("{route} HTTP/1.1"));
                let mut length = 0;
                let mut authorized = false;
                let mut managed = false;
                loop {
                    let mut line = String::new();
                    assert_ne!(request.read_line(&mut line).unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap()
                    }
                    if let Some((name, value)) = line.split_once(':')
                        && name.eq_ignore_ascii_case("x-reeflat-installation")
                    {
                        let decoded = URL_SAFE_NO_PAD.decode(value.trim()).unwrap();
                        let installation: Value = serde_json::from_slice(&decoded).unwrap();
                        assert_eq!(
                            installation,
                            serde_json::json!({"key":URL_SAFE_NO_PAD.encode([37;32]),"displayName":"Reeflat","platform":"windows"})
                        );
                        managed = true;
                    }
                    if line
                        .to_ascii_lowercase()
                        .starts_with("authorization: bearer ")
                    {
                        authorized = true
                    }
                }
                assert_eq!(
                    authorized,
                    route.ends_with("/grants") || route.ends_with("/entitlements")
                );
                assert_eq!(managed, route.ends_with("/login"));
                let mut body = vec![0; length];
                request.read_exact(&mut body).unwrap();
                if route.starts_with("POST") {
                    let input: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(input.as_object().unwrap().len(), 2);
                    for key in if route.ends_with("/login") {
                        ["email", "password"]
                    } else {
                        ["deviceId", "dataSpaceId"]
                    } {
                        assert!(input[key].is_string())
                    }
                }
                write!(
                    stream,
                    "HTTP/1.1 {status} Reply\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    bytes.len()
                )
                .unwrap();
                let _ = stream.write_all(&bytes);
            }
        });
        Self { origin, worker }
    }

    pub fn finish(self) {
        self.worker.join().unwrap()
    }
}
