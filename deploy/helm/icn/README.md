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
| `icn.secrets.jwtSecret` | Gateway JWT secret, passed to `icnd` as `ICN_GATEWAY_JWT_SECRET` (used only if the gateway is enabled; this chart does not enable it) | `""` (required) |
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

## Uninstalling and the identity volume

The data PVC carries `helm.sh/resource-policy: keep`, so **`helm uninstall` does
not delete it**. The volume holds the node identity (`identity.age`) and node
state; deleting it destroys that identity for good.

Consequence: a later `helm install` with the same release name and namespace
adopts the kept PVC (it still carries the release's Helm ownership metadata) and
reuses the **same node identity and state**. The init container
verifies the existing keystore, so the original keystore passphrase is required;
a different one fails the pod. If you want a new node, use a different release
name (new PVC) or destroy the old volume deliberately, as below.

Destroying the identity volume is a deliberate, separate step:

1. Confirm the node identity is no longer needed, or back up `identity.age` and
   its passphrase (and any node state you must keep) first.
2. Uninstall the release: `helm uninstall <release> -n <namespace>`.
3. Find the claim (it is named `<fullname>-pvc`: `<release>-icn-pvc`, or
   `<release>-pvc` when the release name already contains `icn`):
   `kubectl get pvc -n <namespace> -l app.kubernetes.io/instance=<release>`
4. Delete it explicitly: `kubectl delete pvc <name> -n <namespace>`.
   Whether the underlying PersistentVolume and its data are then deleted
   depends on the StorageClass `reclaimPolicy`.

## License

MIT
