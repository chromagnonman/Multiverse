# Multiverse

Multiverse is a Rust workspace for the Verse Edge fleet gateway. The gateway exposes a small HTTP API, Prometheus metrics, and the browser UI. The UI is compiled to WebAssembly and served as static files by the gateway.

## Prerequisites

- Rust 1.85 or newer (the workspace uses Rust edition 2024)
- `wasm32-unknown-unknown` Rust target
- [Trunk](https://trunkrs.dev/) to build the UI
- Docker Engine and Docker Compose for the container setup

Install the UI build tools with:

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk
```

## Build the UI

From the `Multiverse` directory, compile the UI into `crates/ui/dist`:

```sh
cd crates/ui
trunk build --release
cd ../..
```

The gateway serves these files from `crates/ui/dist`. Rebuild the UI after changing its Rust source or `index.html`.

## Run locally

Build the UI first, then start the gateway:

```sh
cargo run --release -p gateway
```

Open <http://localhost:8080/>. The UI polls `/api/fleet` and sends actions to `/api/command`. Prometheus metrics are available at <http://localhost:9090/>. Without `TELEMETRY_DB_PATH`, the gateway uses an in-memory SQLite database.

To persist telemetry locally, set a database path:

```sh
TELEMETRY_DB_PATH=./telemetry.db RUST_LOG=info cargo run --release -p gateway
```

## Run with Docker Compose

Build the UI before building and starting the containers. Compose mounts `crates/ui/dist` into the gateway container, so that directory must contain the generated UI assets.

```sh
cd crates/ui
trunk build --release
cd ../..
docker compose up --build -d
```

The Compose stack provides:

| Service | URL | Notes |
| --- | --- | --- |
| Gateway and UI | <http://localhost:8080/> | UI and HTTP API |
| Gateway metrics | <http://localhost:9090/> | Prometheus scrape endpoint |
| Prometheus | <http://localhost:9091/> | Scrapes the gateway every 2 seconds |
| Grafana | <http://localhost:3000/> | Default credentials: `admin` / `admin` |

The gateway stores its SQLite database in the named `gateway_data` volume. Follow logs with `docker compose logs -f gateway`; stop the stack with `docker compose down`. `docker compose down -v` also deletes the persisted telemetry volume.

## Workspace crates

- `crates/gateway`: HTTP API, static UI hosting, asset workers, and metrics
- `crates/ui`: browser interface compiled to WebAssembly
- `crates/protocol`: device commands and protocol types
- `crates/storage`: SQLite telemetry storage
- `crates/driver-ffi`: C++ hardware abstraction layer bindings

