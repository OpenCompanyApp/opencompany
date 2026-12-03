//! Minimal HTTP fixture server. Each reply is served to one request and the raw
//! request (head plus body) is captured for assertions.

// Every test binary links this module, so a helper one binary uses is dead code in another.
#![allow(dead_code)]

use futures_util::StreamExt;
use opencompany_ai::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{Receiver, channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// One canned HTTP response. `headers` holds raw header lines, each ending in CRLF.
pub struct Reply {
    pub status: String,
    pub kind: String,
    pub headers: String,
    pub body: String,
}

impl Reply {
    pub fn ok(kind: &str, body: String) -> Self {
        Self {
            status: "200 OK".into(),
            kind: kind.into(),
            headers: String::new(),
            body,
        }
    }
}

/// Serve one request. The returned handle yields the captured request text, or
/// panics when the client never connects.
pub fn server(reply: Reply) -> (String, JoinHandle<String>) {
    let (endpoint, requests) = sequence(vec![reply]);
    let handle = thread::spawn(move || requests.recv_timeout(ACCEPT_LIMIT).expect("request"));
    (endpoint, handle)
}

/// How long the server waits for a request before giving up. A case that fails
/// before sending must fail the test instead of hanging it.
const ACCEPT_LIMIT: Duration = Duration::from_secs(30);

/// Serve any number of requests in order on one local port. Each captured request
/// is sent in arrival order; a request that arrives after the replies run out
/// resets the connection.
pub fn sequence(replies: Vec<Reply>) -> (String, Receiver<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let (send, requests) = channel();
    thread::spawn(move || {
        for reply in replies {
            if !serve(&listener, &reply, &send) {
                break;
            }
        }
    });
    (endpoint, requests)
}

/// Accept the next request before the deadline and serve one reply to it.
fn serve(listener: &TcpListener, reply: &Reply, send: &std::sync::mpsc::Sender<String>) -> bool {
    let deadline = std::time::Instant::now() + ACCEPT_LIMIT;
    let (mut socket, _) = loop {
        match listener.accept() {
            Ok(accepted) => break accepted,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() > deadline {
                    return false;
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return false,
        }
    };
    socket.set_nonblocking(false).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&mut socket);
    let mut request = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
            && let Ok(value) = value.trim().parse()
        {
            length = value;
        }
        request.push_str(&line);
    }
    let mut body = vec![0; length];
    let read = reader.read_exact(&mut body).is_ok();
    request.push_str("\r\n");
    if read {
        request.push_str(std::str::from_utf8(&body).unwrap_or(""));
    }
    let _ = send.send(request);
    let head = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\n{}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n",
        reply.status, reply.kind, reply.headers
    );
    if write!(socket, "{head}").is_err() {
        return true;
    }
    // Fixed small fragments so multi-byte characters and frame boundaries split.
    for fragment in reply.body.as_bytes().chunks(17) {
        if write!(socket, "{:x}\r\n", fragment.len())
            .and_then(|_| socket.write_all(fragment))
            .and_then(|_| socket.write_all(b"\r\n"))
            .is_err()
        {
            return true;
        }
    }
    let _ = socket.write_all(b"0\r\n\r\n");
    true
}

pub fn client(provider: &str, endpoint: &str) -> ChatClient {
    let catalog = Catalog::bundled().unwrap();
    let info = catalog.provider(provider).unwrap().clone();
    let auth = match info.auth {
        AuthMode::ApiKey => Credentials::ApiKey("local-test".into()),
        AuthMode::Oauth => Credentials::Codex {
            bearer: "local-test".into(),
            account_id: "fixture-account".into(),
        },
        AuthMode::None => Credentials::None,
    };
    let provider = Provider::new(info, auth, Some(endpoint)).unwrap();
    ChatClient::new(
        reqwest::Client::builder().no_proxy().build().unwrap(),
        provider,
    )
}

/// Collect a stream until it ends, failing on any error event.
pub async fn transcript(mut stream: ChatStream) -> Vec<Event> {
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    events
}

/// Collect a stream until it ends or fails. Opening failures carry no events.
pub async fn drain(result: Result<ChatStream, AiError>) -> (Vec<Event>, Option<AiError>) {
    let mut events = Vec::new();
    let mut stream = match result {
        Ok(stream) => stream,
        Err(error) => return (events, Some(error)),
    };
    while let Some(item) = stream.next().await {
        match item {
            Ok(event) => events.push(event),
            Err(error) => return (events, Some(error)),
        }
    }
    (events, None)
}

pub fn body(request: &str) -> serde_json::Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}

/// The request line, without the HTTP version, for example `POST /chat/completions`.
pub fn path(request: &str) -> &str {
    request
        .lines()
        .next()
        .unwrap_or_default()
        .trim_end_matches(" HTTP/1.1")
}
