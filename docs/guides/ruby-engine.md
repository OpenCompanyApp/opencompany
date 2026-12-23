# The Ruby engine

Code Mode and script routines run Ruby in a separate program called `ruby-engine`. It comes from
[bowerbird-ruby-engine](https://github.com/OpenCompanyApp/bowerbird-ruby-engine) and contains a restricted mruby. The
server never downloads or compiles it while running. Without it `code_exec` answers `engine_unavailable`; the rest of
the application works.

**In the container image** the engine is included and checked against a fixed checksum. There is nothing to do.

**From source** you need Git, Ruby, Rake, jq and a C compiler. Run this from the repository root, before the first Cargo
build, because the Rust client needs the same mruby source:

```sh
bash scripts/prepare-ruby-engine.sh --install
```

It builds the version that `Cargo.toml` pins and installs it as `bin/ruby-engine`, where a server started from the
repository root finds it. Run it again after that version changes. Other forms:

| Command | Result |
| --- | --- |
| `prepare-ruby-engine.sh` | Fetches only the mruby source that the Cargo build needs |
| `prepare-ruby-engine.sh --binary` | Builds the engine in a temporary folder and prints the two settings below |

| Setting | Meaning |
| --- | --- |
| `RUBY_ENGINE_BINARY` | Path of the engine. Default `bin/ruby-engine`, relative to the working directory |
| `RUBY_ENGINE_SHA256` | Expected checksum. When it is set and differs, the server refuses to use the engine |

A saved script is bound to its source and to the engine it was checked with. After either one changes, submit the script
again so it is checked again.
