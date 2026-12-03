//! An operator-configured test guest that disconnects after one host reply.
//! Only the first child is simulated. The restart enters the pinned Ruby guest.

use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, sync::Arc};

use laravel::{
    crypt::{Cipher, Encrypter},
    str::Uuid,
    testing::prelude::Application,
};
use laravel_core::config::EnvInternals;
use sha2::{Digest, Sha256};

struct Fixture(PathBuf);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Override the installation-owned engine only for this test application.
/// The script emits a valid callback, waits for its durable acknowledgement,
/// then exits without a completion frame. The replacement evaluates real Ruby.
pub(super) fn app() -> Application {
    let Some(engine) = std::env::var_os("RUBY_ENGINE_BINARY") else {
        return app::testing::create();
    };
    let engine = PathBuf::from(engine)
        .canonicalize()
        .expect("pinned engine path");
    let fixture = Arc::new(Fixture(
        std::env::temp_dir().join(format!("avok-code-crash-{}", Uuid::new_v4())),
    ));
    fs::create_dir(&fixture.0).expect("fixture directory");
    let guest = fixture.0.join("guest");
    let marker = fixture.0.join("first-attempt");
    let source = format!(
        r#"#!/usr/bin/python3
import json
import os
import struct
import sys

try:
    with open({marker:?}, 'x'):
        pass
except FileExistsError:
    os.execv({engine:?}, [{engine:?}, '--guest'])

source = sys.stdin.buffer
reply = sys.stdout.buffer

def read_frame():
    return json.loads(source.read(struct.unpack('>I', source.read(4))[0]))

request = read_frame()
call = json.dumps({{
    'protocol': request['protocol'], 'execution_id': request['execution_id'],
    'kind': 'call', 'path': 'vfs.write', 'sequence': 1,
    'args': [{{'path': '/docs/by-id/ruby-local-note', 'content': 'Draft', 'mode': 'append'}}],
}}).encode()
reply.write(struct.pack('>I', len(call)))
reply.write(call)
reply.flush()
assert read_frame()['ok']
"#
    );
    fs::write(&guest, &source).expect("fixture guest");
    fs::set_permissions(&guest, fs::Permissions::from_mode(0o700)).expect("fixture mode");
    let mut env = app::testing::environment();
    env.set(vec![
        ("APP_ENV".into(), "testing".into()),
        ("APP_URL".into(), "http://localhost".into()),
        ("QUEUE_CONNECTION".into(), "sync".into()),
        ("CACHE_STORE".into(), "memory".into()),
        ("SESSION_DRIVER".into(), "memory".into()),
        ("APP_KEY".into(), Encrypter::generate_key(Cipher::Aes256Cbc)),
        (
            "RUBY_ENGINE_BINARY".into(),
            guest.to_string_lossy().into_owned(),
        ),
        (
            "RUBY_ENGINE_SHA256".into(),
            hex::encode(Sha256::digest(source)),
        ),
    ]);
    app::app::configure(env)
        .expect("fixture application")
        .with_services(move |services| {
            services.instance(Arc::clone(&fixture));
        })
        .refresh_database()
        .create()
}
