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

Governance requires a node identity. The `init-identity` init container runs the
image's `icn-identity-init` helper before `icnd` starts. It keeps and verifies an
existing keystore. It creates one **only on empty storage**: if the volume
already holds node state but no `identity.age` (a lost or unrestored keystore),
the pod fails rather than minting a new node identity over that state. `icnd`
reads the keystore only at startup. Keep `icn.persistence.enabled` on: with an
`emptyDir` volume every new pod gets a new node identity.

**The keystore passphrase must stay the same for the life of the node.** Generate
it once, store it in your secret manager, and pass the same value on every
`helm upgrade`. A different passphrase does not create a new identity; the pod
fails to start until the original passphrase is supplied.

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
  --set icn.secrets.keystorePassphrase="$KEYSTORE_PASSPHRASE"   # generated ONCE and stored; reuse on upgrade
```

Generate the passphrase once (for example `openssl rand -base64 32`), keep it in
your secret manager, and prefer a values file kept out of git (`-f
values-secrets.yaml`) over `--set`, which leaves the value in shell history.

## License

MIT
