# Multiverse

[![Linux](https://img.shields.io/github/actions/workflow/status/chromagnonman/Multiverse/ci.yml?logo=github&label=Linux)](https://github.com/chromagnonman/Multiverse/actions/workflows/ci.yml)

Multiverse is a Rust fleet gateway with a browser UI, an HTTP API, telemetry storage, and Prometheus metrics. The gateway serves the UI and API on port `8080`; metrics are served on port `9090`.

The current hardware driver and cloud uplink are simulations. The app generates telemetry for three simulated assets, alternates between online and offline uplink states, buffers telemetry in SQLite while offline, and accepts charge, discharge, stop, and clear-fault commands. It is not connected to real batteries or a cloud service yet.

## Prerequisites

- **Docker Compose:** Docker Engine and the Docker Compose plugin. This is all that is needed to build and run the app with Compose; the image build installs the UI build tools and compiles the UI.
- **Kubernetes:** Docker Desktop Kubernetes or another cluster, `kubectl`, and permission to deploy workloads. The cluster needs a storage class that can provision the SQLite persistent volume. For the Docker Desktop kind setup below, install the `kind` CLI to load the locally built image into the cluster.
- **Local Rust development:** Rust 1.89 or newer, the `wasm32-unknown-unknown` target, and Trunk. Install the target and Trunk with the commands in [Run locally without Docker](#run-locally-without-docker).

## Run with Docker Compose

Install Docker Desktop or Docker Engine with the Docker Compose plugin. From the repository root, build and start the gateway, UI, Prometheus, and Grafana:

```sh
docker compose up --build
```

Compose builds the `multiverse-gateway:0.1.0` image and names its container `multiverse-gateway`. The image build compiles both the Rust gateway and the UI, so there is no need to install Rust or Trunk or commit the generated `crates/ui/dist` folder. Docker reuses cached build layers; UI or gateway source changes rebuild the later source-dependent layers.

Grafana loads its Prometheus data source and the Multiverse Gateway dashboard from files under `deploy/grafana/`. The dashboard JSON is stored in the repository, so it can be restored whenever the Grafana container is recreated.

Open the UI at <http://localhost:8080/>. It shows the gateway status and counts for published and SQLite-buffered telemetry. Use the buttons to send 25 kW charge, 25 kW discharge, stop, and clear-fault commands. The gateway API is available at `/api/fleet` and `/api/command` on the same host and port.

The Compose stack also provides:

| Service | URL | Purpose |
| --- | --- | --- |
| Gateway metrics | <http://localhost:9090/> | Prometheus metrics endpoint |
| Prometheus | <http://localhost:9091/> | Scrapes the gateway every 2 seconds |
| Grafana | <http://localhost:3000/> | Grafana; default local login is `admin` / `admin` |

SQLite data is kept in the named `gateway_data` volume across container restarts. Stop the stack with `Ctrl+C` when running in the foreground, or use:

```sh
docker compose down
```

This keeps the stored telemetry. To remove the volume and delete the SQLite data too, run `docker compose down -v`. To run Compose in the background, use `docker compose up --build -d`; follow logs with `docker compose logs -f`.

## Deploy to Kubernetes

The manifests in `deploy/k8s.yml` create the gateway, Prometheus, and Grafana Deployments and Services, configure Prometheus to scrape the gateway, provision Prometheus as Grafana's data source, load the dashboard JSON from `deploy/grafana/`, and create a persistent volume claim for SQLite. Kustomize generates ConfigMaps from the Grafana files in `deploy/kustomization.yaml`.

For the automated Docker Desktop workflow, make sure its Kubernetes cluster is running and `kubectl` can access it. The script also requires the `kind` CLI. From the repository root, run:

```sh
./deploy/k8s-up.sh
```

This builds the gateway and UI image, loads `multiverse-gateway:0.1.0` into kind, applies the manifests, waits for the gateway, Prometheus, and Grafana to become ready, and starts port-forwards for the UI, metrics, Prometheus, and Grafana. The script defaults to kind cluster `desktop` and kubectl context `docker-desktop`; set `KIND_CLUSTER_NAME` or `KUBE_CONTEXT` if yours differs. Open the same URLs listed for Compose above. To stop the port-forwards and scale the workloads to zero while retaining Kubernetes resources and the SQLite PVC, run:

```sh
./deploy/k8s-down.sh
```

The manual steps below are available when you want to run the commands individually instead of using the scripts.

Confirm Kubernetes is running and check the active context:

```sh
kubectl config current-context
kubectl get nodes
```

Build the image with the tag used in `deploy/k8s.yml`:

```sh
docker build -t multiverse-gateway:0.1.0 .
```

Docker Desktop's kind cluster needs the image loaded into its node. Find the cluster name:

```sh
kind get clusters
```

In the tested Docker Desktop setup, this returned `desktop`. Use the name returned by your own command in the load step below; cluster names can differ:

```sh
kind load docker-image multiverse-gateway:0.1.0 --name desktop
```

If you previously deployed the gateway as `verse-telemetry-gateway`, remove the old Deployment and Service before applying the renamed resources. This leaves the SQLite PVC and its data intact:

```sh
kubectl delete deployment verse-telemetry-gateway --ignore-not-found
kubectl delete service verse-telemetry-gateway --ignore-not-found
```

Apply the manifests and wait for all three applications to start:

```sh
kubectl apply -k deploy/
kubectl rollout restart deployment/prometheus
kubectl rollout status deployment/multiverse-gateway
kubectl rollout status deployment/prometheus
kubectl rollout status deployment/grafana
kubectl get pods,pvc,services
```

The pods should be `Running` and the SQLite PVC should be `Bound`. Open three terminals and start port forwarding:

```sh
kubectl port-forward service/multiverse-gateway 8080:8080 9090:9090
```

```sh
kubectl port-forward service/prometheus 9091:9090
```

```sh
kubectl port-forward service/grafana 3000:3000
```

Keep all three port-forward commands running. Open <http://localhost:8080/> for the UI, <http://localhost:9090/> for gateway metrics, <http://localhost:9091/> for Prometheus, and <http://localhost:3000/> for Grafana. Grafana's local login is `admin` / `admin`; Prometheus is provisioned as its default data source, and the Multiverse Gateway dashboard is loaded from the checked-in JSON file. To update the dashboard, replace `deploy/grafana/dashboards/multiverse-gateway.json` with an updated export and rerun `kubectl apply -k deploy/`. The Services are internal to Kubernetes by default. To expose them without port forwarding, configure Ingress or LoadBalancer Services for your cluster.

Remove the Kubernetes resources with `kubectl delete -k deploy/`. This also deletes the PVC resource; whether the underlying volume and SQLite data are retained depends on the cluster's storage class reclaim policy.

## Run locally without Docker

Install Rust 1.85 or newer, the `wasm32-unknown-unknown` target, and Trunk:

```sh
rustup target add wasm32-unknown-unknown
cargo install trunk
```

Build the UI, then start the gateway from the workspace root:

```sh
cd crates/ui
trunk build --release
cd ../..
cargo run --release -p gateway
```

Open <http://localhost:8080/>. To persist the local SQLite database, set a database path:

```sh
TELEMETRY_DB_PATH=./telemetry.db RUST_LOG=info cargo run --release -p gateway
```

Rebuild the UI after changing its Rust source or `crates/ui/index.html`. Generated build output is ignored by Git.

## Workspace crates

- `crates/gateway`: HTTP API, UI hosting, telemetry workers, and metrics
- `crates/ui`: browser interface compiled to WebAssembly
- `crates/protocol`: device commands and protocol types
- `crates/storage`: SQLite telemetry storage
- `crates/driver-ffi`: C++ hardware abstraction layer bindings and simulator
