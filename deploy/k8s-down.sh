#!/usr/bin/env bash
set -Eeuo pipefail

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
KUBE_CONTEXT="${KUBE_CONTEXT:-docker-desktop}"
KUBECTL=(kubectl --context "$KUBE_CONTEXT")
RUN_DIR="${XDG_RUNTIME_DIR:-${TMPDIR:-/tmp}}/multiverse-k8s-${UID:-$(id -u)}"

stop_port_forward() {
  local service="$1"
  shift
  local pid_file="$RUN_DIR/$service.pid"

  local stopped=0
  local pid command_line mapping matches
  while read -r pid command_line; do
    [[ "$pid" =~ ^[0-9]+$ ]] || continue
    [[ "$command_line" == *kubectl* && "$command_line" == *"port-forward service/$service"* ]] || continue
    matches=1
    for mapping in "$@"; do
      if [[ "$command_line" != *"$mapping"* ]]; then
        matches=0
        break
      fi
    done
    (( matches == 1 )) || continue
    if kill "$pid" 2>/dev/null; then
      printf 'Stopped %s port-forward (PID %s).\n' "$service" "$pid"
      stopped=1
    fi
  done < <(ps -eo pid=,args=)

  if (( stopped == 0 )); then
    printf 'No active %s port-forward found.\n' "$service"
  fi
  rm -f "$pid_file"
}

stop_port_forward multiverse-gateway 8080:8080 9090:9090
stop_port_forward prometheus 9091:9090
stop_port_forward grafana 3000:3000

if ! command -v kubectl >/dev/null 2>&1; then
  printf 'kubectl is not installed; stopped managed port-forwards only.\n' >&2
  exit 1
fi

if ! "${KUBECTL[@]}" get nodes >/dev/null 2>&1; then
  printf 'Cannot reach Kubernetes context "%s". Port-forwards were stopped; workloads were left unchanged.\n' "$KUBE_CONTEXT" >&2
  exit 1
fi

for deployment in multiverse-gateway prometheus grafana; do
  if "${KUBECTL[@]}" get deployment "$deployment" >/dev/null 2>&1; then
    "${KUBECTL[@]}" scale "deployment/$deployment" --replicas=0
  else
    printf 'Deployment %s not found; skipping.\n' "$deployment"
  fi
done

printf '\nKubernetes workloads are stopped. Deployments, Services, ConfigMaps, PVC, and dashboard files are retained.\n'
printf 'Port-forwards for these services were stopped whether started by k8s-up.sh or manually in this WSL environment.\n'
printf 'To remove Kubernetes resources too, run: kubectl delete -k %s\n' "$SCRIPT_DIR"
