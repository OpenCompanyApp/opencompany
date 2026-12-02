//! `oc-extract-worker`: the standalone extraction sandbox child.
//!
//! Some deployments prefer a small helper over re-executing the server binary. This
//! binary implements only the child side of [`opencompany_sandbox`]; the server reaches
//! it through `opencompany_extract::Extractor::new(Worker::Binary(path))`. It is never
//! meant to be run by a person: without the hidden subcommand and the environment the
//! supervisor writes, it exits with a protocol error.

fn main() {
    opencompany_extract::run_sandbox_child()
}
