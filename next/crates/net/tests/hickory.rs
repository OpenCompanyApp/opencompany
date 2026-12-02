//! The production resolver path: hickory-resolver answering from a DNS server on loopback,
//! filtered by the policy, all the way to a request.
//!
//! `client.rs` stubs DNS out entirely. This file proves the real wiring: a UDP DNS server
//! answers A and AAAA queries, hickory resolves through it, [`HickoryLookup`] hands the
//! addresses to the filtering resolver, and the client dials (or refuses to dial) the test
//! HTTP server. Nothing leaves loopback.

mod common;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use common::{LOOPBACK, TestServer};
use hickory_proto::op::{Message, OpCode, ResponseCode};
use hickory_proto::rr::rdata::{A, AAAA};
use hickory_proto::rr::{RData, Record, RecordType};
use hickory_resolver::TokioResolver;
use hickory_resolver::config::{
    ConnectionConfig, NameServerConfig, ProtocolConfig, ResolverConfig, ResolverOpts,
};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use tokio::net::UdpSocket;

use net::{
    AddressClass, DeniedAddress, Error, HickoryLookup, Lookup, NetPolicy, Reason, SafeClient,
    TransportKind,
};

/// A UDP DNS server on loopback that answers from `table`. A name that is not in the table
/// is NXDOMAIN; a name that is, but has no record of the queried type, is an empty answer.
async fn dns_server(table: HashMap<String, Vec<IpAddr>>) -> SocketAddr {
    let socket = UdpSocket::bind((LOOPBACK, 0)).await.expect("bind loopback");
    let address = socket.local_addr().expect("bound address");
    let table = Arc::new(table);

    tokio::spawn(async move {
        let mut buffer = vec![0u8; 1500];
        loop {
            let Ok((length, peer)) = socket.recv_from(&mut buffer).await else {
                break;
            };
            let Ok(query) = Message::from_vec(&buffer[..length]) else {
                continue;
            };
            let response = answer(&query, &table);
            if let Ok(bytes) = response.to_vec() {
                let _ = socket.send_to(&bytes, peer).await;
            }
        }
    });
    address
}

/// Builds the DNS response for one query.
fn answer(query: &Message, table: &HashMap<String, Vec<IpAddr>>) -> Message {
    let mut response = Message::response(query.metadata.id, OpCode::Query);
    response.metadata.recursion_available = true;
    let Some(question) = query.queries.first() else {
        response.metadata.response_code = ResponseCode::FormErr;
        return response;
    };
    response.add_query(question.clone());

    let name = question
        .name
        .to_string()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let Some(addresses) = table.get(&name) else {
        response.metadata.response_code = ResponseCode::NXDomain;
        return response;
    };
    let wanted = question.query_type;
    for address in addresses {
        let record = match (wanted, address) {
            (RecordType::A, IpAddr::V4(v4)) => {
                Record::from_rdata(question.name.clone(), 300, RData::A(A(*v4)))
            }
            (RecordType::AAAA, IpAddr::V6(v6)) => {
                Record::from_rdata(question.name.clone(), 300, RData::AAAA(AAAA(*v6)))
            }
            _ => continue,
        };
        response.add_answer(record);
    }
    response
}

/// A hickory resolver whose only name server is `dns`.
fn lookup_pointing_at(dns: SocketAddr) -> Arc<dyn Lookup> {
    let mut connection = ConnectionConfig::new(ProtocolConfig::Udp);
    connection.port = dns.port();
    let name_server = NameServerConfig::new(IpAddr::V4(LOOPBACK), true, vec![connection]);
    let config = ResolverConfig::from_name_servers(vec![name_server]);
    let resolver = TokioResolver::builder_with_config(config, TokioRuntimeProvider::new())
        .with_options(ResolverOpts::default())
        .build()
        .expect("resolver builds");
    Arc::new(HickoryLookup::new(resolver))
}

/// A client whose port allowlist holds the test server's port and nothing else.
fn client_with(server: &TestServer, lookup: Arc<dyn Lookup>, allowlist: &[&str]) -> SafeClient {
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(allowlist.iter().copied())
        .expect("valid entries");
    SafeClient::with_lookup(policy, lookup).expect("client builds")
}

#[tokio::test]
async fn hickory_resolves_a_and_aaaa_records_through_dns() {
    let dns = dns_server(HashMap::from([
        (
            "dual.example".to_owned(),
            vec![IpAddr::V4(LOOPBACK), IpAddr::V6(Ipv6Addr::LOCALHOST)],
        ),
        (
            "v4only.example".to_owned(),
            vec![IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))],
        ),
    ]))
    .await;
    let lookup = lookup_pointing_at(dns);

    let both = [IpAddr::V4(LOOPBACK), IpAddr::V6(Ipv6Addr::LOCALHOST)];
    let mut found = lookup.lookup("dual.example").await.expect("resolves");
    found.sort();
    assert_eq!(found, both);
    // A trailing dot and upper case are the same host.
    let mut found = lookup.lookup("Dual.Example.").await.expect("resolves");
    found.sort();
    assert_eq!(found, both);
    // An A-only name has no AAAA records: the empty AAAA answer is not an error.
    let found = lookup.lookup("v4only.example").await.expect("resolves");
    assert_eq!(found, [IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))]);
}

#[tokio::test]
async fn hickory_reports_a_missing_name_as_not_found() {
    let dns = dns_server(HashMap::new()).await;
    let lookup = lookup_pointing_at(dns);

    let error = lookup
        .lookup("missing.example")
        .await
        .expect_err("no such name");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound, "{error}");
}

#[tokio::test]
async fn a_name_resolving_to_loopback_is_refused_through_the_real_resolver() {
    let server = TestServer::start().await;
    let dns = dns_server(HashMap::from([(
        "rebind.example".to_owned(),
        vec![IpAddr::V4(LOOPBACK)],
    )]))
    .await;

    // Nothing is allowlisted: the name resolves, and its answer is refused at connect time.
    let client = client_with(&server, lookup_pointing_at(dns), &[]);
    let error = client
        .get(server.url_for("rebind.example", "/ok"))
        .expect("the URL rules pass for the name")
        .send()
        .await
        .expect_err("refused");
    assert_eq!(
        error,
        Error::Blocked(Reason::Address {
            denied: DeniedAddress {
                host: "rebind.example".to_owned(),
                ip: IpAddr::V4(LOOPBACK),
                class: AddressClass::Private,
            }
        })
    );
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn an_allowlisted_name_is_reached_through_the_real_resolver() {
    let server = TestServer::start().await;
    let dns = dns_server(HashMap::from([(
        "rebind.example".to_owned(),
        vec![IpAddr::V4(LOOPBACK)],
    )]))
    .await;

    let client = client_with(&server, lookup_pointing_at(dns), &["rebind.example"]);
    let response = client
        .get(server.url_for("rebind.example", "/ok"))
        .expect("allowed")
        .send()
        .await
        .expect("reached");
    assert_eq!(response.status(), 200);
    assert_eq!(response.text().await.expect("body"), "hello");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].host, format!("rebind.example:{}", server.port));
}

#[tokio::test]
async fn a_forbidden_answer_is_refused_through_the_real_resolver() {
    let server = TestServer::start().await;
    let dns = dns_server(HashMap::from([(
        "meta.example".to_owned(),
        vec![IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254))],
    )]))
    .await;

    // The name is allowlisted; the metadata address it resolves to is still refused.
    let client = client_with(&server, lookup_pointing_at(dns), &["meta.example"]);
    let error = client
        .get(server.url_for("meta.example", "/latest/meta-data/"))
        .expect("the URL rules pass for the name")
        .send()
        .await
        .expect_err("refused");
    assert_eq!(
        error,
        Error::Blocked(Reason::Address {
            denied: DeniedAddress {
                host: "meta.example".to_owned(),
                ip: IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
                class: AddressClass::Forbidden,
            }
        })
    );
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn an_unresolvable_name_is_a_dns_failure_through_the_real_resolver() {
    let server = TestServer::start().await;
    let dns = dns_server(HashMap::new()).await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy.total_timeout(Duration::from_secs(10));
    let client = SafeClient::with_lookup(policy, lookup_pointing_at(dns)).expect("client");

    let error = client
        .get(server.url_for("missing.example", "/ok"))
        .expect("the URL rules pass")
        .send()
        .await
        .expect_err("no such name");
    assert!(!error.is_blocked(), "{error:?}");
    assert!(
        matches!(
            &error,
            Error::Transport(transport) if transport.kind() == TransportKind::Dns
        ),
        "{error:?}"
    );
    assert!(error.to_string().contains("missing.example"), "{error}");
    assert_eq!(server.request_count(), 0);
}
