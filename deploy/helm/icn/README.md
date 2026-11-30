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
| `icn.secrets.keystorePassphrase` | Node identity keystore passphrase (required) | `""` |

Governance requires a node identity. The `init-identity` init container creates
the identity keystore on the data volume before `icnd` starts (an existing
keystore is kept); `icnd` reads it only at startup. Keep `icn.persistence.enabled`
on: with an `emptyDir` volume every new pod gets a new node identity.

The chart renders **no liveness or readiness probes**. The earlier probes targeted gateway routes
that do not exist, and the chart does not enable the gateway. `icnd` has no daemon-native health
endpoint yet, so Kubernetes restarts it only when the process exits, and `Ready` means only
"containers started". Run a single replica (`icn.replicaCount: 1`, enforced): one identity and
one locked data dir per volume, rolled out with `strategy: Recreate`.

### Monitoring

| Parameter | Description | Default |
|-----------|-------------|---------|
| `prometheus.enabled` | Enable Prometheus | `true` |
| `grafana.enabled` | Enable Grafana | `true` |

## Installation

```bash
# Basic
helm install icn ./icn

# Production
helm install icn ./icn \
  --set global.domain="mycoop.org" \
  --set icn.secrets.jwtSecret="$(openssl rand -base64 32)" \
  --set icn.secrets.keystorePassphrase="$(openssl rand -base64 32)"
```

## License

MIT
