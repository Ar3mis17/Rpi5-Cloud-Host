# The browser app and the web server of the local stack in compose.local.yaml.

# Same version as in rust-toolchain.toml.
FROM rust:1.100.1-slim-bookworm AS toolchain
# Compilers running at the same time. Fewer need less memory, but even a single one needs 2.3 GB
# for one of the libraries of Trunk.
ARG BUILD_JOBS=default
ENV CARGO_NET_RETRY=5 CARGO_BUILD_JOBS=$BUILD_JOBS
RUN rustup target add wasm32-unknown-unknown
# Compiled here because this works for every architecture. wasm-bindgen has to have the
# version in Cargo.lock. The settings make compiling the tools much faster.
RUN --mount=type=cache,id=ar3mis-web-registry,target=/usr/local/cargo/registry,sharing=locked \
    export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
           CARGO_PROFILE_RELEASE_OPT_LEVEL=1 \
    && cargo install --locked --no-default-features --features rustls trunk@0.22.3 \
    && cargo install --locked wasm-bindgen-cli@0.2.130


FROM toolchain AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
COPY shared shared
COPY frontend frontend
# Cargo wants to see every member of the workspace, but does not build this one.
COPY backend/Cargo.toml backend/Cargo.toml
# See docker/api.Dockerfile for the caches and the timestamps.
RUN --mount=type=cache,id=ar3mis-web-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=ar3mis-web-target,target=/src/target,sharing=locked \
    find shared frontend -name '*.rs' -exec touch {} + \
    && trunk build --config frontend/Trunk.toml --release --dist /out \
    && rm -f /out/.trunk-lock


# Only the finished app, for a web server without Docker. This writes it to a directory:
#   docker build --file docker/web.Dockerfile --target files --output DIRECTORY .
FROM scratch AS files
COPY --from=build /out /


FROM caddy:2.11.9-alpine
COPY docker/web.Caddyfile /etc/caddy/Caddyfile
COPY caddy/config/app.caddy /etc/caddy/app.caddy
COPY --from=files / /srv
EXPOSE 8080
USER 1000:1000
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
    CMD ["wget", "-q", "-O", "/dev/null", "http://127.0.0.1:8080/"]
