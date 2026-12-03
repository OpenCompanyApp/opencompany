//! Shared test infrastructure.
//!
//! An HTTP/1.1 server on `127.0.0.1` that records every request it receives. The tests need
//! no network beyond loopback, and reaching loopback at all requires the operator allowlist,
//! so every end-to-end test doubles as a test of that escape hatch.
// Shared by the test binaries, not all of which use every helper.
#![allow(dead_code)]

use std::collections::HashMap;
use std::future::pending;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// The loopback address every test server listens on.
pub const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;

/// Longest request head the server reads before giving up on a connection.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// Largest body the server will send, whatever a test's path asks for.
const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;

/// One request, as the server saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// The request line, for example `GET /ok HTTP/1.1`.
    pub line: String,
    /// The `Host` header, or an empty string when the request had none.
    pub host: String,
    /// The other headers, in order.
    pub headers: Vec<(String, String)>,
    /// The request body.
    pub body: Vec<u8>,
}

/// A recording HTTP/1.1 server bound to `127.0.0.1:0`.
///
/// Routes (see `respond`): `/ok`, `/echo`, `/bytes/{n}`, `/chunked/{n}`, `/declare-huge`,
/// `/redirect?to={target}&status={code}`, `/silent`, `/stall`, and `404` for anything else.
pub struct TestServer {
    /// The port the server listens on.
    pub port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
    task: JoinHandle<()>,
}

impl TestServer {
    /// Starts the server. It stops when the returned value is dropped.
    pub async fn start() -> Self {
        let listener = TcpListener::bind((LOOPBACK, 0))
            .await
            .expect("binding a loopback listener");
        let port = listener.local_addr().expect("bound address").port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorder = Arc::clone(&seen);

        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&recorder)));
            }
        });

        TestServer { port, seen, task }
    }

    /// `http://127.0.0.1:{port}{path}`.
    pub fn url(&self, path: &str) -> String {
        format!("http://{LOOPBACK}:{}{path}", self.port)
    }

    /// `http://{host}:{port}{path}`, for names a test resolves through a stub lookup.
    pub fn url_for(&self, host: &str, path: &str) -> String {
        format!("http://{host}:{}{path}", self.port)
    }

    /// Every request received so far, in order. A request is recorded before its response
    /// is written, so the list is complete once a client call has returned.
    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().expect("request recorder").clone()
    }

    /// How many requests were received.
    pub fn request_count(&self) -> usize {
        self.seen.lock().expect("request recorder").len()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, recorder: Arc<Mutex<Vec<Seen>>>) {
    let Some((head, mut body)) = read_head(&mut stream).await else {
        return;
    };
    let Some((mut request, content_length)) = parse_head(&head) else {
        return;
    };

    // Body bytes that arrived together with the head were read with it; the rest follows.
    if content_length > 0 {
        if body.len() < content_length {
            let already = body.len();
            body.resize(content_length, 0);
            if stream.read_exact(&mut body[already..]).await.is_err() {
                return;
            }
        }
        request.body = body[..content_length].to_vec();
    }

    recorder
        .lock()
        .expect("request recorder")
        .push(request.clone());
    respond(&mut stream, &request).await;
}

/// Reads until the end of the request head. Returns the head as text and whatever body
/// bytes arrived in the same reads.
async fn read_head(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(end) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
            let body = bytes.split_off(end + 4);
            return Some((String::from_utf8_lossy(&bytes).into_owned(), body));
        }
        if bytes.len() > MAX_HEAD_BYTES {
            return None;
        }
    }
}

/// Splits a request head into its request line, headers and `Content-Length`.
fn parse_head(head: &str) -> Option<(Seen, usize)> {
    let mut lines = head.split("\r\n");
    let line = lines.next()?.to_owned();
    let mut host = String::new();
    let mut headers = Vec::new();
    let mut content_length = 0usize;
    for header in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = header.split_once(':')?;
        let value = value.trim();
        if name.eq_ignore_ascii_case("host") {
            host = value.to_owned();
        } else {
            headers.push((name.to_owned(), value.to_owned()));
        }
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse().ok()?;
        }
    }
    Some((
        Seen {
            line,
            host,
            headers,
            body: Vec::new(),
        },
        content_length,
    ))
}

async fn respond(stream: &mut TcpStream, request: &Seen) {
    let target = request.line.split(' ').nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let params: HashMap<&str, &str> = query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| pair.split_once('='))
        .collect();
    let count = |text: &str| text.parse::<usize>().unwrap_or(0).min(MAX_BODY_BYTES);

    match path {
        "/ok" => {
            reply(
                stream,
                "200 OK",
                &[("Content-Type", "text/plain"), ("Content-Length", "5")],
                b"hello",
            )
            .await;
        }
        "/echo" => {
            let length = request.body.len().to_string();
            reply(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Content-Length", &length),
                ],
                &request.body,
            )
            .await;
        }
        "/declare-huge" => {
            // A length far above any test cap, and then nothing: a client that noticed the
            // header too late would sit here until its timeout.
            write_head(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Content-Length", "1000000000"),
                ],
            )
            .await;
        }
        "/silent" => {
            // Never answers.
            pending::<()>().await;
        }
        "/stall" => {
            // Headers and a first chunk arrive; the rest never does.
            write_head(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Content-Length", "1000000"),
                ],
            )
            .await;
            let _ = stream.write_all(b"0123456789").await;
            let _ = stream.flush().await;
            pending::<()>().await;
        }
        "/redirect" => {
            let status = match params.get("status").copied().unwrap_or("302") {
                "301" => "301 Moved Permanently",
                "303" => "303 See Other",
                "307" => "307 Temporary Redirect",
                "308" => "308 Permanent Redirect",
                _ => "302 Found",
            };
            let location = params.get("to").copied().unwrap_or("/redirect");
            write_head(
                stream,
                status,
                &[("Location", location), ("Content-Length", "0")],
            )
            .await;
        }
        _ if path.starts_with("/bytes/") => {
            let body = vec![b'x'; count(path.trim_start_matches("/bytes/"))];
            let length = body.len().to_string();
            reply(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Content-Length", &length),
                ],
                &body,
            )
            .await;
        }
        _ if path.starts_with("/chunked/") => {
            let total = count(path.trim_start_matches("/chunked/"));
            write_head(
                stream,
                "200 OK",
                &[
                    ("Content-Type", "application/octet-stream"),
                    ("Transfer-Encoding", "chunked"),
                ],
            )
            .await;
            // 1000-byte chunks: a cap that is not a multiple of 1000 is crossed mid-chunk.
            let mut remaining = total;
            while remaining > 0 {
                let size = remaining.min(1000);
                let _ = stream.write_all(format!("{size:x}\r\n").as_bytes()).await;
                let _ = stream.write_all(&vec![b'x'; size]).await;
                let _ = stream.write_all(b"\r\n").await;
                remaining -= size;
            }
            let _ = stream.write_all(b"0\r\n\r\n").await;
            let _ = stream.flush().await;
        }
        _ => {
            reply(stream, "404 Not Found", &[("Content-Length", "0")], b"").await;
        }
    }
}

async fn reply(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)], body: &[u8]) {
    write_head(stream, status, headers).await;
    let _ = stream.write_all(body).await;
    let _ = stream.flush().await;
}

async fn write_head(stream: &mut TcpStream, status: &str, headers: &[(&str, &str)]) {
    let mut head = format!("HTTP/1.1 {status}\r\n");
    for (name, value) in headers {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    // Every response closes the connection: a redirect hop needs a new connection and is
    // its own recorded request.
    head.push_str("Connection: close\r\n\r\n");
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.flush().await;
}
