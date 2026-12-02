//! Minimal HTTP fixture server. Each fixture serves one request and captures its body.

use futures_util::StreamExt;
use opencompany_ai::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct Reply {
    pub status: &'static str,
    pub kind: &'static str,
    pub headers: &'static str,
    pub body: String,
}

impl Reply {
    pub fn ok(kind: &'static str, body: String) -> Self {
        Self {
            status: "200 OK",
            kind,
            headers: "",
            body,
        }
    }
}

pub fn server(reply: Reply) -> (String, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut request = String::new();
        let mut length = 0;
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':')
                && name.eq_ignore_ascii_case("content-length")
            {
                length = value.trim().parse().unwrap();
            }
            request.push_str(&line);
        }
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        request.push_str("\r\n");
        request.push_str(std::str::from_utf8(&body).unwrap());
        write!(socket, "HTTP/1.1 {}\r\nContent-Type: {}\r\n{}Transfer-Encoding: chunked\r\nConnection: close\r\n\r\n", reply.status, reply.kind, reply.headers).unwrap();
        for fragment in reply.body.as_bytes().chunks(17) {
            if write!(socket, "{:x}\r\n", fragment.len())
                .and_then(|_| socket.write_all(fragment))
                .and_then(|_| socket.write_all(b"\r\n"))
                .is_err()
            {
                return request;
            }
        }
        let _ = socket.write_all(b"0\r\n\r\n");
        request
    });
    (endpoint, handle)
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

pub async fn transcript(mut stream: ChatStream) -> Vec<Event> {
    let mut events = Vec::new();
    while let Some(event) = stream.next().await {
        events.push(event.unwrap());
    }
    events
}

pub fn body(request: &str) -> serde_json::Value {
    serde_json::from_str(request.split_once("\r\n\r\n").unwrap().1).unwrap()
}
