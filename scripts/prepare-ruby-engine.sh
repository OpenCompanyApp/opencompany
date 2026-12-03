#!/usr/bin/env bash
# Provision the exact mruby source required by the pinned Rust client's build.
# The Cargo manifest and upstream engine lock file are the source of the pins.
set -euo pipefail

cd "$(dirname "$0")/.."
engine_manifest=$(
    cargo metadata --format-version 1 --locked |
        jq -er '.packages[] | select(.name == "bowerbird-ruby-engine") | .manifest_path'
)
engine_dir=$(dirname "$engine_manifest")
engine_source="$engine_dir/vendor/mruby"
mruby_url=$(jq -er '.upstream' "$engine_dir/engine.lock.json")
mruby_version=$(jq -er '.version' "$engine_dir/engine.lock.json")
mruby_commit=$(jq -er '.commit' "$engine_dir/engine.lock.json")

if [[ ! -d "$engine_source/.git" ]]; then
    mkdir -p "$engine_dir/vendor"
    git clone --quiet --depth 1 --branch "$mruby_version" "$mruby_url" "$engine_source"
fi
if [[ $(git -C "$engine_source" rev-parse HEAD) != "$mruby_commit" ]]; then
    echo "The Ruby engine's mruby source is at an unexpected commit." >&2
    exit 1
fi

if [[ ${1:-} == --binary || ${1:-} == --install ]]; then
    engine_target="${RUNNER_TEMP:-${TMPDIR:-/tmp}}/opencompany-ruby-engine"
    cargo build --manifest-path "$engine_manifest" --locked --target-dir "$engine_target" --bin ruby-engine
    binary="$engine_target/debug/ruby-engine"
    if [[ $1 == --install ]]; then
        install -D -m 0555 "$binary" bin/ruby-engine
        exit
    fi
    checksum=$(sha256sum "$binary" | cut -d ' ' -f1)
    printf 'RUBY_ENGINE_BINARY=%s\nRUBY_ENGINE_SHA256=%s\n' "$binary" "$checksum"
fi
