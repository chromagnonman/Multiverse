# --- Stage 1: Builder (Rust + C++20 + libclang for bindgen) ---
FROM rust:1-bookworm AS builder

RUN apt-get update && apt-get install -y --no-install-recommends \
    g++ \
    clang \
    libclang-dev \
    && rm -rf /var/lib/apt/lists/*

RUN rustup target add wasm32-unknown-unknown && cargo install trunk --locked

WORKDIR /app

# Copy workspace manifests first to cache dependency compilation
COPY Cargo.toml Cargo.lock ./
COPY crates/protocol/Cargo.toml crates/protocol/Cargo.toml
COPY crates/storage/Cargo.toml crates/storage/Cargo.toml
COPY crates/driver-ffi/Cargo.toml crates/driver-ffi/Cargo.toml
COPY crates/gateway/Cargo.toml crates/gateway/Cargo.toml
COPY crates/ui/Cargo.toml crates/ui/Cargo.toml

# Create dummy sources to pre-build external dependencies
RUN mkdir -p crates/protocol/src crates/storage/src crates/driver-ffi/src crates/gateway/src crates/ui/src && \
    echo "pub fn dummy() {}" > crates/protocol/src/lib.rs && \
    echo "pub fn dummy() {}" > crates/storage/src/lib.rs && \
    echo "pub fn dummy() {}" > crates/driver-ffi/src/lib.rs && \
    echo "fn main() {}" > crates/gateway/src/main.rs && \
    echo "pub fn dummy() {}" > crates/ui/src/lib.rs && \
    cargo build --release -p gateway || true

# Copy real source files + C++ HAL + build.rs and build release binary
COPY crates crates
RUN touch crates/*/src/*.rs crates/driver-ffi/build.rs && \
    cargo build --release -p gateway && \
    cd crates/ui && trunk build --release

# --- Stage 2: Minimal Runtime ---
FROM debian:bookworm-slim AS runtime

RUN useradd --create-home --uid 10001 edgeuser && \
    mkdir -p /data && chown -R edgeuser:edgeuser /data

WORKDIR /app
COPY --from=builder /app/target/release/gateway /usr/local/bin/gateway
COPY --from=builder /app/crates/ui/dist /app/crates/ui/dist

USER edgeuser
ENV TELEMETRY_DB_PATH=/data/telemetry.db
ENV RUST_LOG=info

EXPOSE 8080 9090
ENTRYPOINT ["/usr/local/bin/gateway"]
