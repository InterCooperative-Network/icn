# ICN Helm Chart

Official Helm chart for deploying ICN on Kubernetes.

## Quick Start

```bash
helm install my-icn ./icn
```

## Prerequisites

- Kubernetes 1.20+
- Helm 3.0+
- PersistentVolume support
- (Optional) cert-manager
- (Optional) nginx-ingress

## Parameters

### ICN Node

| Parameter | Description | Default |
|-----------|-------------|---------|
| `icn.replicaCount` | Replicas | `1` |
| `icn.image.repository` | Image | `icn/icnd` |
| `icn.persistence.size` | Storage | `10Gi` |
| `icn.secrets.jwtSecret` | JWT secret | `change-me` |

### Node configuration

The chart renders a ConfigMap carrying `icn.toml` and runs `icnd --config /etc/icn/icn.toml`.

| Parameter | Description | Default |
|-----------|-------------|---------|
| `icn.config.metricsBindAddr` | Address the Prometheus exporter binds inside the pod (unauthenticated plain HTTP) | `127.0.0.1` |
| `icn.config.metricsPort` | Exporter port | `9100` |
| `icn.config.mdnsEnabled` | mDNS LAN discovery (a pod network has no multicast link) | `false` |

With the default loopback bind nothing outside the pod can scrape the exporter, so the chart
renders no `prometheus.io/*` annotations, no metrics `containerPort` and no metrics Service. To
let Prometheus scrape the pod, set `icn.config.metricsBindAddr` to a pod-reachable address
(`0.0.0.0` for IPv4 pods, `::` for dual-stack or IPv6) and admit only your Prometheus with a
NetworkPolicy (see `deploy/k8s/network-policies.yaml`); the chart then renders the annotations and
the metrics Service. A wildcard bind exposes the exporter to everything that can reach the pod IP.

```bash
helm install icn ./icn --set icn.config.metricsBindAddr="0.0.0.0"
```

### Monitoring

| Parameter | Description | Default |
|-----------|-------------|---------|
| `prometheus.enabled` | Read by no rendered template; this chart deploys no Prometheus | `true` |
| `grafana.enabled` | Read only by `secret.yaml.example` (not rendered); this chart deploys no Grafana | `true` |

## Installation

```bash
# Basic
helm install icn ./icn

# Production
helm install icn ./icn \
  --set global.domain="mycoop.org" \
  --set icn.secrets.jwtSecret="$(openssl rand -base64 32)"
```

## License

MIT
