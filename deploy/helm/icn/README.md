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
Before this, the chart rendered no configuration and ran `icnd` on its built-in defaults. The
rendered file reproduces those defaults, except for the two postures made explicit below.

| Parameter | Description | Default |
|-----------|-------------|---------|
| `icn.config.metricsBindAddr` | Address the Prometheus exporter binds inside the pod (unauthenticated plain HTTP) | `127.0.0.1` |
| `icn.config.mdnsEnabled` | mDNS LAN discovery (a pod network has no multicast link) | `false` |
| `icn.config.metricsPort` | Exporter port | `9100` |
| `icn.config.dataDir` | Daemon data directory | `/home/icn/.local/share/icn` |
| `icn.config.listenAddr` | QUIC listen address | `[::]:7777` |
| `icn.config.rpcPort` / `healthPort` / `logLevel` | Built-in defaults | `5601` / `8080` / `info` |

**Pre-existing mismatches, not fixed by this change.** The chart's volume is mounted at
`/data/icn` and its p2p `containerPort` / Service use `3000/UDP`, but the daemon's built-in data
directory is `$HOME/.local/share/icn` and its built-in listen address is `[::]:7777`. So, as
before, the node's state is not on the PVC and the p2p Service forwards to a port nothing
listens on. The `dataDir` default above is the built-in value for the in-repo images that run as
user `icn` (`useradd -m`, `HOME=/home/icn`); an image running as root would use
`/root/.local/share/icn`, and the `icn/icnd` image is built by none of the in-repo Dockerfiles,
so check yours. To opt in:
- `--set icn.config.dataDir=/data/icn` stores state on the PVC. The volume must be writable by
  the container user. The chart sets no `securityContext` / `fsGroup`, so on a root-owned volume
  a non-root image will not start; add a pod `securityContext` (`runAsUser`, `fsGroup`) first.
  Nothing from the previous data directory is migrated.
- `--set icn.config.listenAddr='[::]:3000'` makes the QUIC listener match the p2p Service, which
  is `type: LoadBalancer` by default and so publishes the P2P port externally.

**Metrics.** With the default loopback bind nothing outside the pod can scrape the exporter, so
the chart renders no `prometheus.io/*` annotations, no metrics `containerPort` and no metrics
Service. To let Prometheus scrape the pod, set `icn.config.metricsBindAddr` to a pod-reachable
address (`0.0.0.0` for IPv4 pods, `::` for dual-stack or IPv6); the chart then renders the
annotations and the metrics Service. A wildcard bind exposes the exporter to everything that can
reach the pod IP, so admit only your Prometheus. Illustrative NetworkPolicy using this chart's pod
labels (adjust the Prometheus selectors and the port; not applied or tested):

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata:
  name: icn-metrics-from-prometheus
spec:
  podSelector:
    matchLabels:
      app.kubernetes.io/name: icn
      app.kubernetes.io/instance: <release-name>
  policyTypes: [Ingress]
  ingress:
  - from:
    - namespaceSelector:
        matchLabels:
          kubernetes.io/metadata.name: monitoring
      podSelector:
        matchLabels:
          app.kubernetes.io/name: prometheus
    ports:
    - protocol: TCP
      port: 9100
```

(Selecting the pods with an Ingress policy makes every other ingress to them default-deny, so
add rules for the gateway and p2p ports too.) `deploy/k8s/network-policies.yaml` is for the
`icn` namespace manifests (`app: icn, component: daemon`) and does not select this chart's pods.

```bash
helm install icn ./icn --set icn.config.metricsBindAddr="0.0.0.0" \
  --set icn.secrets.jwtSecret="$(openssl rand -base64 32)" \
  --set grafana.adminPassword="$(openssl rand -base64 16)"
```

**Not verified.** `helm` is not installed here, so this chart was not rendered with helm. The
templates were hand-substituted and the resulting `icn.toml` was loaded with
`icnd --validate-config` (default `127.0.0.1`, `0.0.0.0`, `::`). Helm's whitespace trimming, the
`checksum/config` include and `nindent` output were not exercised. No pod was started, and PVC
ownership against a real image was not checked.

### Monitoring

| Parameter | Description | Default |
|-----------|-------------|---------|
| `prometheus.enabled` | Read by no template; this chart deploys no Prometheus | `true` |
| `grafana.enabled` | Read only by `templates/secret.yaml.example`; this chart deploys no Grafana | `true` |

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
