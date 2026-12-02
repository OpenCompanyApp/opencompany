//! Rebuild when a migration is added or removed from the embedded migration list.

fn main() {
    println!("cargo::rerun-if-changed=database/migrations");
}
