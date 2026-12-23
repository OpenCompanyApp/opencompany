# syntax=docker/dockerfile:1.29.0@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

ARG AVOK_BINARY=source-binary

# Keep this version equal to .node-version, which CI reads.
FROM node:26.15.1-alpine@sha256:5f34ae846dc28d3666d2929d94301a3cf79ca946c36f467525ee869dfb171e33 AS spa
WORKDIR /src
COPY package.json package-lock.json ./
COPY clients/web/package.json ./clients/web/package.json
RUN npm ci --workspace @opencompany/web --ignore-scripts --no-audit --no-fund
COPY clients/web ./clients/web
COPY public ./public
# The SPA and its assets share Avok's root URL.
RUN VITE_SPA_BASE_PATH=/ npm run build --workspace @opencompany/web

# Keep this version equal to rust-toolchain.toml.
FROM rust:1.100.0-trixie@sha256:e84068000361bf3d4a5ba2b7647f62893528b1eb9f847d7a23b493f5ce8ea254 AS rust-build
WORKDIR /src
COPY Cargo.toml Cargo.lock rust-toolchain.toml ./
COPY .cargo ./.cargo
COPY apps ./apps
COPY crates ./crates
COPY scripts/prepare-ruby-engine.sh ./scripts/prepare-ruby-engine.sh
# The VFS embeds its language-neutral command reference at compile time.
COPY tests/conformance ./tests/conformance
RUN apt-get update && apt-get install -y --no-install-recommends git jq ruby rake \
    && rm -rf /var/lib/apt/lists/*
RUN bash scripts/prepare-ruby-engine.sh
RUN cargo build --locked --release -p avok --bin avok

FROM scratch AS source-binary
COPY --from=rust-build /src/target/release/avok /avok

# CI sets AVOK_BINARY=prebuilt and provides a named build context containing /avok.
FROM ${AVOK_BINARY} AS selected-binary

FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime-base
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl libgcc-s1 tini \
    && rm -rf /var/lib/apt/lists/*

# Avok does not yet embed the engine guest. Ship the same checksum-pinned,
# native release and keep it outside writable storage.
FROM runtime-base AS mruby
ARG TARGETARCH
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) sha256=3c4b1d629d4813b5ffa977fc1559844c58ea94ffd391a6ffce9e7ac0b016605c ;; \
      arm64) sha256=5d52067f4f25301925cdf92507fbadc11e987ac2c8ea3cd347ac81b7fd7691ad ;; \
      *) echo "Unsupported Ruby engine architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    release=bowerbird-ruby-engine-v0.1.0-rc.1-linux-$TARGETARCH; \
    cd /tmp; \
    curl -fsSL "https://github.com/OpenCompanyApp/bowerbird-ruby-engine/releases/download/v0.1.0-rc.1/$release.tar.gz" -o engine.tar.gz; \
    echo "$sha256  engine.tar.gz" | sha256sum -c -; \
    tar -xzf engine.tar.gz "$release/bin/ruby-engine" "$release/LICENSE" "$release/NOTICE"; \
    install -m 0555 "$release/bin/ruby-engine" /usr/local/bin/ruby-engine; \
    install -D -m 0444 "$release/LICENSE" /usr/local/share/licenses/ruby-engine/LICENSE; \
    install -D -m 0444 "$release/NOTICE" /usr/local/share/licenses/ruby-engine/NOTICE; \
    sha256sum /usr/local/bin/ruby-engine > /usr/local/share/ruby-engine.sha256

# Trixie's glibc supports both the source build and the Ubuntu 24.04 CI build.
FROM runtime-base AS runtime
LABEL org.opencontainers.image.source="https://github.com/OpenCompanyApp/opencompany" \
      org.opencontainers.image.licenses="AGPL-3.0-only"
ENV APP_ENV=production APP_DEBUG=false APP_BASE_PATH=/app \
    SERVER_HOST=0.0.0.0 SERVER_PORT=8000 TRUSTED_HOSTS=127.0.0.1 \
    SPA_DIST_DIR=/app/public SPA_BASE_PATH=/ \
    RUBY_ENGINE_BINARY=/usr/local/bin/ruby-engine
WORKDIR /app
RUN groupadd --system --gid 10001 avok \
    && useradd --system --uid 10001 --gid avok --no-create-home avok \
    && install -d -o avok -g avok /app/storage /app/storage/app \
       /app/storage/app/private /app/storage/app/public /app/storage/logs
COPY --chmod=0555 --from=selected-binary /avok /usr/local/bin/avok
COPY --from=mruby /usr/local/bin/ruby-engine /usr/local/bin/ruby-engine
COPY --from=mruby /usr/local/share/ruby-engine.sha256 /usr/local/share/ruby-engine.sha256
COPY --from=mruby /usr/local/share/licenses/ruby-engine /usr/local/share/licenses/ruby-engine
COPY --chmod=0444 LICENSE.md /usr/local/share/licenses/avok/LICENSE.md
COPY --from=spa /src/public /app/public
COPY --chmod=0555 docker/start-avok.sh /usr/local/bin/start-avok

USER avok
EXPOSE 8000
HEALTHCHECK --interval=10s --timeout=5s --start-period=60s --retries=5 \
    CMD curl --fail --silent --show-error --noproxy '*' "http://127.0.0.1:${SERVER_PORT}/up" || exit 1
ENTRYPOINT ["/usr/bin/tini", "--"]
CMD ["/usr/local/bin/start-avok"]
