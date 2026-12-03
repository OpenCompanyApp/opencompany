//! Regressions at Avok's shared-engine boundary, with no database or provider.

use std::{
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use app::domains::code_mode::sandbox;
use bowerbird_ruby_engine::{AsyncHost, Client, Execution, HostError, protocol::Request};
use serde_json::{Value, json};

#[derive(Default)]
struct Host(AtomicUsize);

impl AsyncHost for Host {
    async fn call(&self, _: &str, _: Vec<Value>) -> Result<Value, HostError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(json!({"ok": true}))
    }
}

fn binary() -> Option<PathBuf> {
    let binary = std::env::var_os("RUBY_ENGINE_BINARY");
    if binary.is_none() {
        assert!(
            std::env::var_os("GITHUB_ACTIONS").is_none(),
            "Rust CI must provision the pinned engine"
        );
        eprintln!("Set RUBY_ENGINE_BINARY to run the Code Mode security tests.");
    }
    binary.map(PathBuf::from)
}

fn request(source: &str) -> Request {
    sandbox::request("security-test", source.into(), false, vec![])
}

async fn run(client: &Client, request: Request, host: &Host) -> Execution {
    sandbox::execute(
        client,
        request,
        host,
        tokio::time::Instant::now() + sandbox::EXECUTION_BUDGET,
    )
    .await
    .expect("structured engine completion")
}

#[tokio::test]
async fn memory_instruction_and_cpu_budgets_are_terminal() {
    let Some(binary) = binary() else { return };
    let client = Client::new(binary).unwrap();
    let host = Host::default();
    for (source, kind) in [
        (
            "begin; 'x' * 100000000; rescue Exception; retry; end",
            "memory_limit",
        ),
        (
            "begin; loop {}; rescue Exception; retry; end",
            "instruction_limit",
        ),
        (
            "begin; x = 'x' * 1000000; loop { x.reverse! }; rescue Exception; retry; end",
            "cpu_limit",
        ),
    ] {
        let mut request = request(source);
        if kind == "cpu_limit" {
            // Exercise the same native CPU watchdog without taking a full second.
            request.limits.cpu_ms = 30;
        }
        let failure = run(&client, request, &host).await.completion.error.unwrap();
        assert_eq!(failure.kind, kind, "{}", failure.message);
    }
    // A subsequent attempt runs in a fresh guest after the failed children.
    assert_eq!(
        run(&client, request("6 * 7"), &host)
            .await
            .completion
            .result,
        42
    );
}

#[tokio::test]
async fn validation_and_capability_budgets_bound_guest_dispatch() {
    let Some(binary) = binary() else { return };
    let client = Client::new(binary).unwrap();
    let host = Host::default();
    let mut request = sandbox::request(
        "validate",
        "app.test.read".into(),
        true,
        vec!["test.read".into()],
    );
    assert!(request.catalog.is_empty());
    assert!(
        run(&client, request, &host)
            .await
            .completion
            .error
            .is_none()
    );
    assert_eq!(host.0.load(Ordering::Relaxed), 0);

    request = sandbox::request(
        "execute",
        "51.times { app.test.read }".into(),
        false,
        vec!["test.read".into()],
    );
    assert!(
        run(&client, request, &host)
            .await
            .completion
            .error
            .is_some()
    );
    assert_eq!(host.0.load(Ordering::Relaxed), 50);
}

#[tokio::test]
async fn wall_and_output_caps_bound_the_invocation() {
    let Some(binary) = binary() else { return };
    let client = Client::new(binary).unwrap();
    let host = Host::default();
    let mut looping = request("loop {}");
    looping.limits.instructions = 100_000_000;
    looping.limits.wall_ms = 25;
    assert!(
        run(&client, looping, &host)
            .await
            .completion
            .error
            .is_some()
    );

    let logs = run(&client, request("10.times { puts 'x' * 16000 }; 42"), &host).await;
    assert!(serde_json::to_vec(&logs.logs).unwrap().len() <= 64 * 1024 + 128);
    let result = run(&client, request("'x' * 2000000"), &host).await;
    assert!(result.completion.error.is_some());
    assert!(result.completion.result.is_null());
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn guest_crash_is_isolated_and_seccomp_blocks_ambient_io() {
    use std::os::unix::process::ExitStatusExt;

    let Some(binary) = binary() else { return };
    // These are the pinned engine's own native sandbox self-tests. SIGSYS
    // demonstrates that the OS filter applies below Ruby's profile checks.
    for capability in ["file", "network", "process"] {
        let status = Command::new(&binary)
            .arg(format!("--isolation-probe={capability}"))
            .env_clear()
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(31), "{capability}: {status}");
    }
    let dead_guest = Client::new("/usr/bin/false").unwrap();
    let completion = sandbox::execute(
        &dead_guest,
        request("42"),
        &Host::default(),
        tokio::time::Instant::now() + Duration::from_secs(2),
    )
    .await
    .expect("supervisor reports the isolated guest exit")
    .completion;
    assert_eq!(completion.error.unwrap().kind, "guest_terminated");
    let client = Client::new(binary).unwrap();
    assert_eq!(
        run(&client, request("42"), &Host::default())
            .await
            .completion
            .result,
        42
    );
}
