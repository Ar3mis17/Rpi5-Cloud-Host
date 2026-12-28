# The API server, for x86-64 and ARM64 (Raspberry Pi 5). Build it from the root of the
# repository, for example with: docker compose build api

# Same version as in rust-toolchain.toml.
FROM rust:1.100.1-slim-bookworm AS build
ENV CARGO_NET_RETRY=5
# Compilers running at the same time. Fewer need less memory.
ARG BUILD_JOBS=default
WORKDIR /src

COPY Cargo.toml Cargo.lock ./
COPY .cargo .cargo
# Lets SQLx check the queries without a database, see .cargo/config.toml.
COPY .sqlx .sqlx
COPY shared shared
COPY backend backend
# Cargo wants to see every member of the workspace, but does not build this one.
COPY frontend/Cargo.toml frontend/Cargo.toml

# The caches keep compiled dependencies between builds. Cargo compares timestamps, which
# say nothing about files from another checkout, so the own code is always recompiled.
RUN --mount=type=cache,id=ar3mis-api-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=ar3mis-api-target,target=/src/target,sharing=locked \
    find shared backend -name '*.rs' -exec touch {} + \
    && cargo build --release --locked --package backend --jobs "$BUILD_JOBS" \
    && install -D target/release/ar3mis-cloud /out/ar3mis-cloud \
    && mkdir /out/data


FROM debian:bookworm-slim
COPY --from=build /out/ar3mis-cloud /usr/local/bin/ar3mis-cloud
# Gives a new volume an owner who can write to it. Bind mounts keep theirs.
COPY --from=build --chown=1000:1000 /out/data /data

# Inside of a container, 127.0.0.1 cannot be reached from outside of it.
ENV AR3MIS_HOST=0.0.0.0 AR3MIS_PORT=8000 AR3MIS_STORAGE_ROOT=/data
EXPOSE 8000
USER 1000:1000
HEALTHCHECK --interval=30s --timeout=10s --start-period=90s --retries=3 \
    CMD ["ar3mis-cloud", "healthcheck"]
ENTRYPOINT ["ar3mis-cloud"]
CMD ["serve"]
