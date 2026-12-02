//! End-to-end behaviour of [`SafeClient`] against a loopback HTTP server.
//!
//! Every test here runs with a stub resolver ([`StaticLookup`]), so DNS is deterministic and
//! nothing leaves loopback. The production resolver is exercised in `hickory.rs`.
//!
//! Reaching the loopback server needs the operator allowlist, and that is deliberate: the
//! allowlist is the only door to a private address, and these tests walk through it.

mod common;

use std::error::Error as _;
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{LOOPBACK, TestServer};
use futures_util::StreamExt;
use net::{
    AddressClass, ConfigError, DeniedAddress, Error, Method, NetPolicy, PortPolicy, Reason,
    RedirectPolicy, SafeClient, StaticLookup, TransportKind, policy_denial,
};
use reqwest::StatusCode;

/// The address every cloud metadata service answers on.
const METADATA: std::net::IpAddr =
    std::net::IpAddr::V4(std::net::Ipv4Addr::new(169, 254, 169, 254));

/// A client that may connect to the test server's port and nothing else.
fn strict_client(server: &TestServer, lookup: StaticLookup) -> SafeClient {
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client builds")
}

/// A client that may connect to the test server's port and to loopback addresses.
fn loopback_client(server: &TestServer, lookup: StaticLookup) -> SafeClient {
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client builds")
}

/// A client that follows up to `max_hops` redirects, re-validating each.
fn redirecting_client(server: &TestServer, lookup: StaticLookup, max_hops: usize) -> SafeClient {
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    policy.redirects(RedirectPolicy::revalidate(max_hops));
    SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client builds")
}

/// Sends `builder` and requires the policy to refuse it, returning the reason.
fn refusal(error: Error) -> Reason {
    match error {
        Error::Blocked(reason) => reason,
        other => panic!("expected the policy to refuse the request, got {other:?}"),
    }
}

/// The address refusal inside an error that must be a policy refusal.
fn address_refusal(error: Error) -> DeniedAddress {
    match refusal(error) {
        Reason::Address { denied } => denied,
        other => panic!("expected an address refusal, got {other:?}"),
    }
}

/// A loopback port nothing listens on, for connection failures. Not the server's port.
fn closed_port(server: &TestServer) -> u16 {
    let listener = TcpListener::bind((LOOPBACK, 0)).expect("bind loopback");
    let port = listener.local_addr().expect("bound address").port();
    assert_ne!(port, server.port);
    port
}

/// `error` is a transport failure of the given kind.
fn is_transport(error: &Error, kind: TransportKind) -> bool {
    matches!(error, Error::Transport(transport) if transport.kind() == kind)
}

// ---------------------------------------------------------------------------
// Literals and the allowlist

#[tokio::test]
async fn a_private_ip_literal_is_refused_before_anything_is_sent() {
    let server = TestServer::start().await;
    let client = strict_client(&server, StaticLookup::empty());

    let error = client
        .get(server.url("/ok"))
        .expect_err("the URL check refuses a loopback literal");

    assert_eq!(
        address_refusal(error),
        DeniedAddress {
            host: "127.0.0.1".to_owned(),
            ip: std::net::IpAddr::V4(LOOPBACK),
            class: AddressClass::Private,
        }
    );
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn an_allowlisted_private_network_is_reachable() {
    let server = TestServer::start().await;
    let client = loopback_client(&server, StaticLookup::empty());

    let response = client
        .get(server.url("/ok"))
        .expect("the allowlist covers loopback")
        .send()
        .await
        .expect("the request reaches the server");

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.text().await.expect("body"), "hello");
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].line, "GET /ok HTTP/1.1");
    assert_eq!(requests[0].host, format!("127.0.0.1:{}", server.port));
}

#[tokio::test]
async fn the_port_allowlist_and_the_address_allowlist_are_both_required() {
    let server = TestServer::start().await;

    // Loopback is allowlisted, but only ports 80 and 443 may be connected to.
    let mut policy = NetPolicy::new();
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");
    assert_eq!(
        refusal(client.get(server.url("/ok")).expect_err("refused")),
        Reason::Port { port: server.port }
    );

    // Any port, but loopback is not allowlisted: the URL check refuses the literal.
    let mut policy = NetPolicy::new();
    policy.any_port();
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");
    let error = client.get(server.url("/ok")).expect_err("refused");
    assert_eq!(address_refusal(error).class, AddressClass::Private);

    // A network that does not cover the address is no help either.
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["10.0.0.0/8"])
        .expect("valid entry");
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");
    let error = client.get(server.url("/ok")).expect_err("refused");
    assert_eq!(
        address_refusal(error),
        DeniedAddress {
            host: "127.0.0.1".to_owned(),
            ip: std::net::IpAddr::V4(LOOPBACK),
            class: AddressClass::Private,
        }
    );
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn metadata_and_link_local_are_refused_even_with_a_total_allowlist() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.any_port();
    policy
        .allow_private_hosts(["0.0.0.0/0", "::/0"])
        .expect("these entries contain private addresses");
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");

    // Under this allowlist every private address is reachable ...
    let response = client
        .get(server.url("/ok"))
        .expect("loopback is covered by 0.0.0.0/0")
        .send()
        .await
        .expect("reachable");
    assert_eq!(response.status(), StatusCode::OK);

    // ... and none of these is.
    for (url, class) in [
        (
            "http://169.254.169.254/latest/meta-data/",
            AddressClass::Forbidden,
        ),
        (
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
            AddressClass::Forbidden,
        ),
        (
            "http://100.100.100.200/latest/meta-data/",
            AddressClass::Forbidden,
        ),
        (
            "http://[fd00:ec2::254]/latest/meta-data/",
            AddressClass::Forbidden,
        ),
        ("http://[fe80::1]/", AddressClass::Forbidden),
        ("http://0.0.0.0/", AddressClass::Forbidden),
        ("http://192.0.2.1/", AddressClass::Forbidden),
    ] {
        let error = client.get(url).expect_err("refused");
        assert_eq!(address_refusal(error).class, class, "{url}");
    }
    let error = client
        .get("http://metadata.google.internal/computeMetadata/v1/")
        .expect_err("refused");
    assert_eq!(
        refusal(error),
        Reason::Hostname {
            host: "metadata.google.internal".to_owned()
        }
    );
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn a_blocked_literal_in_every_shorthand_form_never_reaches_the_server() {
    let server = TestServer::start().await;
    let client = strict_client(&server, StaticLookup::empty());

    // The URL parser folds these into 127.0.0.1 or ::1 before the policy sees them.
    let port = server.port;
    for url in [
        format!("http://2130706433:{port}/ok"),
        format!("http://0x7f.0.0.1:{port}/ok"),
        format!("http://127.1:{port}/ok"),
        format!("http://0177.0.0.1:{port}/ok"),
        format!("http://[::1]:{port}/ok"),
        format!("http://[::ffff:127.0.0.1]:{port}/ok"),
    ] {
        let error = client.get(url.clone()).expect_err("refused");
        assert_eq!(address_refusal(error).class, AddressClass::Private, "{url}");
    }
    assert_eq!(server.request_count(), 0);
}

// ---------------------------------------------------------------------------
// DNS: the re-binding path

#[tokio::test]
async fn a_public_looking_name_that_resolves_to_loopback_is_refused_at_connect_time() {
    let server = TestServer::start().await;
    // The URL rules pass: `rebind.example` is an ordinary host name. The refusal can only
    // come from the resolver, at connect time.
    let lookup =
        StaticLookup::empty().with_host("Rebind.Example.", [std::net::IpAddr::V4(LOOPBACK)]);
    let client = strict_client(&server, lookup);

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
                ip: std::net::IpAddr::V4(LOOPBACK),
                class: AddressClass::Private,
            }
        })
    );
    assert!(error.is_blocked());
    assert_eq!(server.request_count(), 0, "nothing was dialled");
}

#[tokio::test]
async fn an_allowlisted_host_name_reaches_the_private_address_it_resolves_to() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["rebind.example"])
        .expect("valid entry");
    let lookup =
        StaticLookup::empty().with_host("rebind.example", [std::net::IpAddr::V4(LOOPBACK)]);
    let client = SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client");

    let response = client
        .get(server.url_for("rebind.example", "/ok"))
        .expect("allowed")
        .send()
        .await
        .expect("the allowlist opens the private answer");
    assert_eq!(response.status(), StatusCode::OK);
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].host, format!("rebind.example:{}", server.port));
}

#[tokio::test]
async fn a_forbidden_answer_is_dropped_even_for_an_allowlisted_host() {
    let server = TestServer::start().await;
    // The same name answers with loopback and with the metadata address: only loopback is
    // dialled; the metadata address is dropped from the answer.
    let lookup = StaticLookup::empty()
        .with_host("mixed.example", [std::net::IpAddr::V4(LOOPBACK), METADATA]);
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["mixed.example", "0.0.0.0/0", "::/0"])
        .expect("valid entries");
    let client = SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client");

    let response = client
        .get(server.url_for("mixed.example", "/ok"))
        .expect("allowed")
        .send()
        .await
        .expect("one permitted address remains");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(server.request_count(), 1);

    // IPv4-mapped spellings are classified by the IPv4 address they carry: with nothing
    // allowlisted, the mapped metadata address is reported as the IPv4 address it is.
    let lookup = StaticLookup::empty().with_host(
        "meta.example",
        [
            std::net::IpAddr::V6(std::net::Ipv6Addr::new(
                0, 0, 0, 0, 0, 0xffff, 0xa9fe, 0xa9fe,
            )),
            std::net::IpAddr::V6(std::net::Ipv6Addr::new(
                0, 0, 0, 0, 0, 0xffff, 0x7f00, 0x0001,
            )),
        ],
    );
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    let client = SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client");
    let error = client
        .get(server.url_for("meta.example", "/ok"))
        .expect("the URL rules pass")
        .send()
        .await
        .expect_err("refused");
    assert_eq!(
        address_refusal(error),
        DeniedAddress {
            host: "meta.example".to_owned(),
            ip: METADATA,
            class: AddressClass::Forbidden,
        }
    );
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn a_name_without_a_usable_answer_is_a_dns_failure_not_a_policy_refusal() {
    let server = TestServer::start().await;
    let lookup = StaticLookup::empty().with_host("empty.example", Vec::new());
    let client = strict_client(&server, lookup);

    for host in ["empty.example", "unknown.example"] {
        let error = client
            .get(server.url_for(host, "/ok"))
            .expect("the URL rules pass")
            .send()
            .await
            .expect_err("the name has no address to dial");
        assert!(!error.is_blocked(), "{host}: {error:?}");
        assert!(
            is_transport(&error, TransportKind::Dns),
            "{host}: {error:?}"
        );
        assert!(error.to_string().contains(host), "{error}");
    }
    assert_eq!(server.request_count(), 0);
}

// ---------------------------------------------------------------------------
// Redirects

#[tokio::test]
async fn redirects_are_not_followed_by_default() {
    let server = TestServer::start().await;
    let client = loopback_client(&server, StaticLookup::empty());

    let response = client
        .get(server.url("/redirect?to=/ok"))
        .expect("allowed")
        .send()
        .await
        .expect("the redirect response itself is returned");
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(server.request_count(), 1);

    // Not even to the metadata address: the 3xx is all the caller gets.
    let target = "http://169.254.169.254/latest/meta-data/";
    let response = client
        .get(server.url(&format!("/redirect?to={target}")))
        .expect("allowed")
        .send()
        .await
        .expect("returned as a 302");
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(server.request_count(), 2);
}

#[tokio::test]
async fn revalidated_redirects_are_followed_to_allowed_targets() {
    let server = TestServer::start().await;
    let lookup =
        StaticLookup::empty().with_host("rebind.example", [std::net::IpAddr::V4(LOOPBACK)]);
    let client = redirecting_client(&server, lookup, 3);

    // A relative Location, an absolute one to the same literal host, and one to a host name
    // that resolves to loopback: each is checked and followed.
    let cases = [
        ("/redirect?to=/ok".to_owned(), server.url("/ok")),
        (
            format!("/redirect?to={}", server.url("/ok")),
            server.url("/ok"),
        ),
        (
            format!("/redirect?to={}", server.url_for("rebind.example", "/ok")),
            server.url_for("rebind.example", "/ok"),
        ),
    ];
    for (path, final_url) in &cases {
        let before = server.request_count();
        let response = client
            .get(server.url(path))
            .expect("allowed")
            .send()
            .await
            .unwrap_or_else(|error| panic!("{path}: {error:?}"));
        assert_eq!(response.status(), StatusCode::OK, "{path}");
        assert_eq!(response.url().as_str(), final_url, "{path}");
        assert_eq!(server.request_count(), before + 2, "{path}");
    }

    // A chain of three redirects is within the limit of three.
    let inner = "/redirect?to=/ok";
    let middle = format!("/redirect?to={}", server.url(inner));
    let outer = format!("/redirect?to={}", server.url(&middle));
    let response = client
        .get(server.url(&outer))
        .expect("allowed")
        .send()
        .await
        .expect("the chain is followed");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        server.request_count(),
        10,
        "three cases of two, then a chain of four"
    );
}

#[tokio::test]
async fn every_redirect_hop_is_checked_against_the_same_rules() {
    let server = TestServer::start().await;
    let client = redirecting_client(&server, StaticLookup::empty(), 3);
    let port = server.port;

    for (target, expected) in [
        // A literal that is not globally routable.
        (
            "http://169.254.169.254/latest/meta-data/".to_owned(),
            Reason::Address {
                denied: DeniedAddress {
                    host: "169.254.169.254".to_owned(),
                    ip: METADATA,
                    class: AddressClass::Forbidden,
                },
            },
        ),
        // Credentials in the target.
        (
            format!("http://user:secret@127.0.0.1:{port}/ok"),
            Reason::Credentials,
        ),
        // A local host name that is not allowlisted, although its address is.
        (
            format!("http://localhost:{port}/ok"),
            Reason::Hostname {
                host: "localhost".to_owned(),
            },
        ),
    ] {
        let before = server.request_count();
        let error = match client
            .get(server.url(&format!("/redirect?to={target}")))
            .expect("the first hop is allowed")
            .send()
            .await
        {
            Err(error) => error,
            Ok(response) => panic!(
                "{target}: the redirect was followed to {}",
                response.status()
            ),
        };
        assert_eq!(refusal(error), expected, "{target}");
        assert_eq!(
            server.request_count(),
            before + 1,
            "{target}: only the first hop was sent"
        );
    }

    // Another scheme. The policy refuses the target when reqwest hands it over (ftp), and
    // reqwest leaves the 3xx as the response when it cannot resolve the target at all
    // (file). Either way nothing but the first hop is ever sent.
    for (target, scheme) in [
        ("file:///etc/passwd", "file"),
        (&format!("ftp://127.0.0.1:{port}/ok"), "ftp"),
    ] {
        let before = server.request_count();
        let outcome = client
            .get(server.url(&format!("/redirect?to={target}")))
            .expect("the first hop is allowed")
            .send()
            .await;
        match outcome {
            Err(error) => assert_eq!(
                refusal(error),
                Reason::Scheme {
                    scheme: scheme.to_owned(),
                },
                "{target}"
            ),
            Ok(response) => {
                assert_eq!(response.status(), StatusCode::FOUND, "{target}");
                assert_eq!(
                    response.url().as_str(),
                    server.url(&format!("/redirect?to={target}"))
                );
            }
        }
        assert_eq!(
            server.request_count(),
            before + 1,
            "{target}: only the first hop was sent"
        );
    }

    // A port that is not on the allowlist: the test server's port is the only allowed one.
    let other = closed_port(&server);
    let error = client
        .get(server.url(&format!("/redirect?to=http://127.0.0.1:{other}/ok")))
        .expect("the first hop is allowed")
        .send()
        .await
        .expect_err("the port is refused");
    assert_eq!(refusal(error), Reason::Port { port: other });
    assert_eq!(server.request_count(), 6);
}

#[tokio::test]
async fn a_redirect_target_is_resolved_through_the_filter() {
    let server = TestServer::start().await;
    // Both hops are host names resolving to loopback. Only the first is allowlisted.
    let lookup = StaticLookup::empty()
        .with_host("first.example", [std::net::IpAddr::V4(LOOPBACK)])
        .with_host("second.example", [std::net::IpAddr::V4(LOOPBACK)]);
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["first.example"])
        .expect("valid entry");
    policy.redirects(RedirectPolicy::revalidate(3));
    let client = SafeClient::with_lookup(policy, Arc::new(lookup.clone())).expect("client");

    let target = server.url_for("second.example", "/ok");
    let first_hop = server.url_for("first.example", &format!("/redirect?to={target}"));
    let error = client
        .get(first_hop.clone())
        .expect("allowed")
        .send()
        .await
        .expect_err("the second hop resolves to a private address");
    assert_eq!(
        error,
        Error::Blocked(Reason::Address {
            denied: DeniedAddress {
                host: "second.example".to_owned(),
                ip: std::net::IpAddr::V4(LOOPBACK),
                class: AddressClass::Private,
            }
        })
    );
    assert_eq!(server.request_count(), 1);

    // With the second name allowlisted too, the hop is followed.
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["first.example", "second.example"])
        .expect("valid entries");
    policy.redirects(RedirectPolicy::revalidate(3));
    let client = SafeClient::with_lookup(policy, Arc::new(lookup)).expect("client");
    let response = client
        .get(first_hop)
        .expect("allowed")
        .send()
        .await
        .expect("followed");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(server.request_count(), 3);
}

#[tokio::test]
async fn a_refused_hop_ends_a_chain_that_started_out_fine() {
    let server = TestServer::start().await;
    let client = redirecting_client(&server, StaticLookup::empty(), 3);

    // Allowed hop, allowed hop, then the metadata address.
    let blocked = "http://169.254.169.254/latest/meta-data/";
    let second = server.url(&format!("/redirect?to={blocked}"));
    let first = server.url(&format!("/redirect?to={second}"));
    let error = client
        .get(first)
        .expect("allowed")
        .send()
        .await
        .expect_err("the third hop is refused");
    assert_eq!(address_refusal(error).class, AddressClass::Forbidden);
    assert_eq!(server.request_count(), 2);
}

#[tokio::test]
async fn redirect_chains_are_bounded() {
    let server = TestServer::start().await;
    // The server's `/redirect` points at itself when given no target.
    let loop_url = server.url("/redirect");

    let client = redirecting_client(&server, StaticLookup::empty(), 2);
    let error = client
        .get(loop_url.clone())
        .expect("allowed")
        .send()
        .await
        .expect_err("the chain never ends on its own");
    assert_eq!(error, Error::TooManyRedirects { limit: 2 });
    assert_eq!(
        server.request_count(),
        3,
        "the initial request and two redirects"
    );

    // A hop limit of zero behaves like not following redirects at all.
    let client = redirecting_client(&server, StaticLookup::empty(), 0);
    let response = client
        .get(loop_url)
        .expect("allowed")
        .send()
        .await
        .expect("the 302 is returned");
    assert_eq!(response.status(), StatusCode::FOUND);
    assert_eq!(server.request_count(), 4);
}

// ---------------------------------------------------------------------------
// Response size

#[tokio::test]
async fn the_response_cap_is_enforced_while_the_body_streams() {
    let server = TestServer::start().await;
    let client = loopback_client(&server, StaticLookup::empty());

    // Chunked, so there is no Content-Length to check: the cap is enforced on the stream.
    let fetched = client
        .get(server.url("/chunked/5000"))
        .expect("allowed")
        .fetch_bytes(5000)
        .await
        .expect("a body exactly at the cap is complete");
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.bytes.len(), 5000);
    assert_eq!(fetched.url.to_string(), server.url("/chunked/5000"));

    for path in ["/chunked/5001", "/chunked/200000"] {
        let error = match client
            .get(server.url(path))
            .expect("allowed")
            .fetch_bytes(5000)
            .await
        {
            Err(error) => error,
            Ok(fetched) => panic!("{path}: {} bytes were read", fetched.bytes.len()),
        };
        assert_eq!(error, Error::TooLarge { limit: 5000 }, "{path}");
        assert!(error.is_too_large());
    }

    // A body with a Content-Length is capped the same way.
    let error = client
        .get(server.url("/bytes/5001"))
        .expect("allowed")
        .fetch_bytes(5000)
        .await
        .expect_err("too large");
    assert_eq!(error, Error::TooLarge { limit: 5000 });
    let fetched = client
        .get(server.url("/bytes/5000"))
        .expect("allowed")
        .fetch_bytes(5000)
        .await
        .expect("at the cap");
    assert_eq!(fetched.bytes.len(), 5000);

    // A cap of zero allows only an empty body.
    let empty = client
        .get(server.url("/bytes/0"))
        .expect("allowed")
        .fetch_bytes(0)
        .await
        .expect("empty body");
    assert!(empty.bytes.is_empty());
    let error = client
        .get(server.url("/ok"))
        .expect("allowed")
        .fetch_bytes(0)
        .await
        .expect_err("any byte is too much");
    assert_eq!(error, Error::TooLarge { limit: 0 });
}

#[tokio::test]
async fn a_declared_length_above_the_cap_is_refused_without_reading() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    // Long enough that waiting for the body would be obvious.
    policy.total_timeout(Duration::from_secs(30));
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");

    let started = Instant::now();
    let error = client
        .get(server.url("/declare-huge"))
        .expect("allowed")
        .fetch_bytes(1024)
        .await
        .expect_err("refused");
    assert_eq!(error, Error::TooLarge { limit: 1024 });
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the header alone decides"
    );
}

#[tokio::test]
async fn the_capped_stream_yields_the_prefix_then_fails() {
    let server = TestServer::start().await;
    let client = loopback_client(&server, StaticLookup::empty());

    let response = client
        .get(server.url("/chunked/2500"))
        .expect("allowed")
        .send_capped(2000)
        .await
        .expect("the response headers arrive");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.limit(), 2000);
    assert_eq!(
        response
            .headers()
            .get("transfer-encoding")
            .and_then(|value| value.to_str().ok()),
        Some("chunked")
    );

    let mut stream = response.into_body();
    let mut received = 0usize;
    let outcome = loop {
        match stream.next().await {
            Some(Ok(chunk)) => received += chunk.len(),
            Some(Err(error)) => break Some(error),
            None => break None,
        }
    };
    assert_eq!(outcome, Some(Error::TooLarge { limit: 2000 }));
    assert!(
        received > 0 && received <= 2000,
        "received {received} bytes"
    );
    // The stream is finished after the failure.
    assert!(stream.next().await.is_none());
}

// ---------------------------------------------------------------------------
// Timeouts

#[tokio::test]
async fn the_total_timeout_covers_a_server_that_never_responds() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    policy.total_timeout(Duration::from_millis(300));
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");

    let started = Instant::now();
    let error = client
        .get(server.url("/silent"))
        .expect("allowed")
        .send()
        .await
        .expect_err("timed out");
    assert!(error.is_timeout(), "{error:?}");
    assert!(is_transport(&error, TransportKind::Timeout), "{error:?}");
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn the_total_timeout_keeps_running_while_the_body_streams() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    policy.total_timeout(Duration::from_millis(300));
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");

    // The headers and a first chunk arrive; the body then stalls until the deadline. The
    // cap is above the declared length, so the header check passes and the body is read.
    let error = client
        .get(server.url("/stall"))
        .expect("allowed")
        .fetch_bytes(2_000_000)
        .await
        .expect_err("the body never completes");
    assert!(error.is_timeout(), "{error:?}");
}

// ---------------------------------------------------------------------------
// Errors, and the doors out of the crate

#[tokio::test]
async fn errors_never_contain_a_path_a_query_or_a_credential() {
    let server = TestServer::start().await;
    let client = strict_client(&server, StaticLookup::empty());

    // A policy refusal of a URL whose path and query hold secrets.
    let refused_address = client
        .get(server.url("/secretpath/p?token=abc"))
        .expect_err("refused");
    assert_eq!(
        address_refusal(refused_address.clone()).class,
        AddressClass::Private
    );
    // Credentials in a URL.
    let refused_credentials = client
        .get("http://user:secret@8.8.8.8/secretpath/p?token=abc")
        .expect_err("credentials are refused");
    assert_eq!(refusal(refused_credentials.clone()), Reason::Credentials);
    // An unparsable URL that happens to contain a credential.
    let unparsable = client.get("http://user:secret@").expect_err("not a URL");
    assert_eq!(unparsable, Error::InvalidUrl);

    // A transport failure on a URL with secrets in its path and query.
    let mut policy = NetPolicy::new();
    policy.any_port();
    policy
        .allow_private_hosts(["127.0.0.0/8"])
        .expect("loopback is allowlistable");
    let client = SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).expect("client");
    let transport = client
        .get(format!(
            "http://127.0.0.1:{}/secretpath/p?token=abc",
            closed_port(&server)
        ))
        .expect("allowed")
        .send()
        .await
        .expect_err("nothing listens there");
    assert!(
        is_transport(&transport, TransportKind::Connect),
        "{transport:?}"
    );

    for error in [
        &refused_address,
        &refused_credentials,
        &unparsable,
        &transport,
    ] {
        let mut text = format!("{error} {error:?}");
        let mut cause = error.source();
        while let Some(current) = cause {
            text.push_str(&current.to_string());
            text.push_str(&format!("{current:?}"));
            cause = current.source();
        }
        for secret in ["secret", "token", "abc", "secretpath", "user"] {
            assert!(
                !text.contains(secret),
                "{text:?} must not contain {secret:?}"
            );
        }
    }
}

#[tokio::test]
async fn execute_checks_the_url_whatever_built_the_request() {
    let server = TestServer::start().await;
    let client = strict_client(&server, StaticLookup::empty());

    // A builder from a plain reqwest client, pointing at the metadata address.
    let elsewhere = reqwest::Client::builder().build().expect("client builds");
    let request = elsewhere
        .get("http://169.254.169.254/latest/meta-data/")
        .build()
        .expect("request builds");
    let error = client.execute(request).await.expect_err("refused");
    assert_eq!(address_refusal(error).class, AddressClass::Forbidden);

    // And one from this client's own raw client.
    let request = client
        .reqwest_client()
        .get(server.url_for("10.0.0.1", "/ok"))
        .build()
        .expect("request builds");
    let error = client.execute(request).await.expect_err("refused");
    assert_eq!(address_refusal(error).class, AddressClass::Private);
    assert_eq!(server.request_count(), 0);
}

#[tokio::test]
async fn the_raw_client_filters_dns_answers_but_cannot_see_ip_literals() {
    let server = TestServer::start().await;
    let lookup =
        StaticLookup::empty().with_host("rebind.example", [std::net::IpAddr::V4(LOOPBACK)]);
    let client = strict_client(&server, lookup);
    let raw = client.reqwest_client();

    // A host name that resolves to loopback is refused by the resolver, and the refusal
    // can be recognised from the `reqwest::Error`.
    let error = raw
        .get(server.url_for("rebind.example", "/ok"))
        .send()
        .await
        .expect_err("refused at connect time");
    assert_eq!(
        policy_denial(&error).expect("the policy refusal is recovered"),
        Error::Blocked(Reason::Address {
            denied: DeniedAddress {
                host: "rebind.example".to_owned(),
                ip: std::net::IpAddr::V4(LOOPBACK),
                class: AddressClass::Private,
            }
        })
    );
    assert_eq!(server.request_count(), 0);

    // A lookup failure on the raw client is not a policy denial.
    let error = raw
        .get(server.url_for("unknown.example", "/ok"))
        .send()
        .await
        .expect_err("unresolvable");
    assert!(policy_denial(&error).is_none());

    // The documented gap: a literal host never reaches the resolver, so the raw client
    // connects. `SafeClient::request` exists to check it first. If this assertion ever
    // fails, reqwest started routing literals through the resolver: update it together
    // with the `reqwest_client` docs and the crate docs.
    let response = raw
        .get(server.url("/ok"))
        .send()
        .await
        .expect("the raw client does not check literals");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(server.request_count(), 1);
}

#[tokio::test]
async fn requests_carry_their_method_headers_and_body() {
    let server = TestServer::start().await;
    let client = loopback_client(&server, StaticLookup::empty());

    let fetched = client
        .post(server.url("/echo"))
        .expect("allowed")
        .header("content-type", "text/plain")
        .body("the body")
        .fetch_bytes(1024)
        .await
        .expect("sent");
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.bytes.as_ref(), b"the body");

    let requests = server.requests();
    assert_eq!(requests[0].line, "POST /echo HTTP/1.1");
    assert_eq!(requests[0].body, b"the body");
    assert!(
        requests[0]
            .headers
            .iter()
            .any(|(name, value)| name == "content-type" && value == "text/plain")
    );

    // The other helpers all go through the same check.
    let head = client
        .head(server.url("/ok"))
        .expect("allowed")
        .send()
        .await;
    assert_eq!(head.expect("sent").status(), StatusCode::OK);
    for method in ["PUT", "PATCH", "DELETE"] {
        let request = client
            .request(
                Method::from_bytes(method.as_bytes()).expect("valid method"),
                server.url("/echo"),
            )
            .expect("allowed")
            .body("x");
        assert!(request.send().await.is_ok(), "{method}");
    }
    for method in ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"] {
        let refused = client
            .request(
                Method::from_bytes(method.as_bytes()).expect("valid method"),
                "http://169.254.169.254/",
            )
            .expect_err("refused");
        assert_eq!(
            address_refusal(refused).class,
            AddressClass::Forbidden,
            "{method}"
        );
    }
    assert_eq!(server.request_count(), 5);
}

#[tokio::test]
async fn a_zero_timeout_is_refused_when_the_client_is_built() {
    let server = TestServer::start().await;
    let mut policy = NetPolicy::new();
    policy.ports([server.port]);
    policy.total_timeout(Duration::ZERO);
    assert_eq!(
        SafeClient::with_lookup(policy, Arc::new(StaticLookup::empty())).err(),
        Some(Error::InvalidPolicy(ConfigError::ZeroTimeout {
            which: "total timeout"
        }))
    );

    let policy = NetPolicy::new();
    assert_eq!(policy.port_policy(), &PortPolicy::http_and_https());
    let client = SafeClient::with_lookup(policy.clone(), Arc::new(StaticLookup::empty()))
        .expect("client builds");
    assert_eq!(client.policy(), &policy);
    let clone = client.clone();
    assert!(clone.get("http://8.8.8.8/").is_ok());
    assert!(format!("{clone:?}").contains("SafeClient"));
}
