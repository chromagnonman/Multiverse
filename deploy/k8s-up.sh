#!/usr/bin/env bash
set -Eeuo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd -- "$SCRIPT_DIR/.." && pwd)"
IMAGE="multiverse-gateway:0.1.0"
KIND_CLUSTER_NAME="${KIND_CLUSTER_NAME:-desktop}"
KUBE_CONTEXT="${KUBE_CONTEXT:-docker-desktop}"
KUBECTL=(kubectl --context "$KUBE_CONTEXT")
RUN_DIR="${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}/multiverse-k8s-${UID:-$(id -u)}"

for tool in docker kind kubectl; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    printf 'Required command not found: %s\n' "$tool" >&2
    exit 1
  fi
done

if ! kind get clusters | grep -Fxq "$KIND_CLUSTER_NAME"; then
  printf 'kind cluster "%s" was not found. Set KIND_CLUSTER_NAME to a name from `kind get clusters`.\n' "$KIND_CLUSTER_NAME" >&2
  exit 1
fi

"${KUBECTL[@]}" wait --for=condition=Ready nodes --all --timeout=120s

mkdir -p "$RUN_DIR"
for service in multiverse-gateway prometheus grafana; do
  pid_file="$RUN_DIR/$service.pid"
  if [[ -f "$pid_file" ]]; then
    old_pid="$(<"$pid_file")"
    if [[ "$old_pid" =~ ^[0-9]+$ ]] && kill -0 "$old_pid" 2>/dev/null; then
      old_command="$(ps -p "$old_pid" -o args= 2>/dev/null || true)"
      if [[ "$old_command" == *"port-forward service/$service"* ]]; then
        printf 'A managed port-forward for %s is already running. Run deploy/k8s-down.sh first.\n' "$service" >&2
        exit 1
      fi
    fi
  fi
  rm -f "$pid_file"
done

printf 'Building %s (this also builds the UI)...\n' "$IMAGE"
(cd "$PROJECT_ROOT" && docker compose build gateway)

printf 'Loading %s into kind cluster %s...\n' "$IMAGE" "$KIND_CLUSTER_NAME"
kind load docker-image "$IMAGE" --name "$KIND_CLUSTER_NAME"

printf 'Applying Kubernetes manifests...\n'
"${KUBECTL[@]}" apply -k "$SCRIPT_DIR"
"${KUBECTL[@]}" rollout restart deployment/prometheus

for deployment in multiverse-gateway prometheus grafana; do
  "${KUBECTL[@]}" rollout status "deployment/$deployment" --timeout=180s
done

FORWARD_PIDS=()
cleanup_failed_forwards() {
  local status=$?
  if (( status != 0 )); then
    for pid in "${FORWARD_PIDS[@]}"; do
      kill "$pid" 2>/dev/null || true
    done
  fi
}
trap cleanup_failed_forwards EXIT

start_port_forward() {
  local service="$1"
  shift
  local pid_file="$RUN_DIR/$service.pid"
  local log_file="$RUN_DIR/$service.log"

  nohup "${KUBECTL[@]}" port-forward "service/$service" "$@" >"$log_file" 2>&1 </dev/null &
  local pid=$!
  FORWARD_PIDS+=("$pid")
  printf '%s\n' "$pid" >"$pid_file"

  for _ in {1..40}; do
    if grep -q 'Forwarding from' "$log_file"; then
      printf '%s port-forward ready (%s)\n' "$service" "$(head -n 1 "$log_file")"
      return 0
    fi
    if ! kill -0 "$pid" 2>/dev/null; then
      cat "$log_file" >&2
      return 1
    fi
    sleep 0.25
  done

  printf 'Timed out starting port-forward for %s:\n' "$service" >&2
  cat "$log_file" >&2
  return 1
}

start_port_forward multiverse-gateway 8080:8080 9090:9090
start_port_forward prometheus 9091:9090
start_port_forward grafana 3000:3000

printf '\nUI:        http://localhost:8080/\n'
printf 'Metrics:   http://localhost:9090/\n'
printf 'Prometheus: http://localhost:9091/\n'
printf 'Grafana:   http://localhost:3000/ (admin / admin)\n'
printf '\nUse deploy/k8s-down.sh to stop the port-forwards and workloads.\n'
printf 'Kubernetes context: %s; kind cluster: %s.\n' "$KUBE_CONTEXT" "$KIND_CLUSTER_NAME"
