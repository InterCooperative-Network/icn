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
| `icn.gateway.enabled` | Run the HTTP gateway and render its Service, probes, credential and `[gateway]` config | `false` |
| `icn.gateway.bindHost` | Address the gateway binds in the pod. REQUIRED when enabled; no wildcard default | `""` |
| `icn.ingress.enabled` | Publish the gateway outside the cluster (requires `icn.gateway.enabled`) | `false` |
| `icn.secrets.jwtSecret` | Gateway JWT secret, at least 32 bytes; required only when the gateway is enabled | `""` |

### Node configuration

The chart renders a ConfigMap carrying `icn.toml` and runs `icnd --config /etc/icn/icn.toml`.
Before this, the chart rendered no configuration and set no container `args`, so the pod ran
whatever the image's `CMD` said. The rendered file uses `icnd`'s built-in defaults, except for
the two postures made explicit below. **This is image-dependent** (a caveat worth carrying into
the PR description):

| Image | Prior `CMD` / behaviour | With this chart |
|-------|-------------------------|-----------------|
| `Dockerfile` (user `icn`) | `CMD []`: built-in defaults | same effective settings; only the metrics bind and mDNS are explicit |
| `docker/Dockerfile` (user `icn`) | `CMD --data-dir /data --log-level info` | the chart's `args` replace `CMD`: data dir moves from `/data` to `/home/icn/.local/share/icn` (both writable, both off the PVC) |
| `deploy/Dockerfile.icnd` (builds `icn/icnd`, the chart's default repository; root) | `CMD --config /root/.icn/icn.toml`, a file nothing creates: the previous pod could not start | the pod starts; data in `/home/icn/.local/share/icn` |

Check which image you deploy before upgrading an existing release.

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
user `icn` (`useradd -m`, `HOME=/home/icn`). `deploy/Dockerfile.icnd` (which builds `icn/icnd`)
runs as root, where the daemon's own built-in data directory would be `/root/.local/share/icn`;
the chart still renders `/home/icn/.local/share/icn` there, so set `dataDir` to match your image
if that matters. To opt in:
- `--set icn.config.dataDir=/data/icn` stores state on the PVC. The volume must be writable by
  the container user. The chart sets no `securityContext` / `fsGroup`, so on a root-owned volume
  a non-root image will not start; add a pod `securityContext` (`runAsUser`, `fsGroup`) first.
  Nothing from the previous data directory is migrated.
- `--set icn.config.mdnsEnabled=true` turns LAN discovery on. It only helps if your CNI forwards
  multicast (UDP 5353) between pods (often only with `hostNetwork`); that has not been checked on
  any cluster here. It announces the node's DID, host name and QUIC port to the link.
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
  --set grafana.adminPassword="$(openssl rand -base64 16)"
```

The gateway is off. To enable it deliberately (a decision, not a default):

```bash
helm install icn ./icn --set icn.gateway.enabled=true --set icn.gateway.bindHost="0.0.0.0" \
  --set icn.secrets.jwtSecret="$(openssl rand -base64 32)" \
  --set grafana.adminPassword="$(openssl rand -base64 16)"
```

`icn.gateway.bindHost` has no default and the chart fails without it; `0.0.0.0` makes the API
reachable from the pod network, and `icn.ingress.enabled=true` additionally publishes it outside
the cluster. The chart's Secret reaches the daemon as `ICN_GATEWAY_JWT_SECRET`.

**Verification.** The chart was rendered with `helm template` (Helm v4.3.3) and each rendered
`icn.toml` (default, `metricsBindAddr` `0.0.0.0` / `::`, `mdnsEnabled=true`, a changed `dataDir`
and `listenAddr`) was loaded with `icnd --validate-config`. No `helm install` or `helm upgrade`
was run, no pod was started, and PVC ownership against a real image and CNI multicast were not
checked. `helm lint` reports one error on this chart before and after this change:
`templates/secret.yaml.example: file extension '.example' not valid` (Helm still renders that
file, so the name is misleading).

### Monitoring

| Parameter | Description | Default |
|-----------|-------------|---------|
| `prometheus.enabled` | Read by no template; this chart deploys no Prometheus | `true` |
| `grafana.enabled` | Read only by `templates/secret.yaml.example`; this chart deploys no Grafana | `true` |

## Upgrading

For a release created with the chart as it was before the `icn-config` ConfigMap existed. Every
statement below comes from `helm template` renders; nothing was applied to a cluster.

Preview what your values will produce before you upgrade (`my-values.yaml` is the values you
installed with; the two secrets are required):

```bash
helm template icn ./icn -f my-values.yaml --namespace icn --is-upgrade > upgraded.yaml
```

1. **The default render removes the metrics Service.** With the default
   `icn.config.metricsBindAddr` (`127.0.0.1`) the chart no longer renders the `icn-metrics`
   Service, the `prometheus.io/scrape` and `prometheus.io/port` pod annotations or the `metrics`
   `containerPort`. Anything that scrapes the pod through them (annotation-based discovery, a
   target on `icn-metrics`) silently loses its target after the upgrade. To keep scraping, set
   `icn.config.metricsBindAddr` to `0.0.0.0` (IPv4 pods) or `::` (dual-stack / IPv6) in your
   values, which restores all three, and add the NetworkPolicy described above.
2. **The upgrade rolls the pod.** The Deployment gains a `checksum/config` annotation,
   `args: [--config, /etc/icn/icn.toml]` and a read-only `config` volume backed by the new
   `icn-config` ConfigMap, so the pod template changes and the pod is replaced. The Deployment
   selector and the PVC are unchanged. Which `CMD` the `args` replace depends on your image (see
   the table above).
3. **`helm upgrade --reuse-values` fails at render.** Reusing the values of a release made with
   the old chart supplies no `icn.config`, and the templates read `.Values.icn.config`: the render
   stops with `nil pointer evaluating interface {}.metricsBindAddr` and nothing is applied. This
   was reproduced two ways, neither against a release: rendering this chart with the previous
   chart's `values.yaml`, and the equivalent one-liner (a values set with no `icn.config`):

   ```bash
   helm template icn ./icn --namespace icn -f my-values.yaml --set icn.config=null
   ```

   Use `--reset-then-reuse-values` instead if your Helm has it (listed by `helm upgrade --help` in Helm v4.3.3: it
   starts from the values built into the new chart, applies the last release's values and then
   your `--set` / `-f` overrides), or pass your values explicitly with `-f my-values.yaml`.
4. **The gateway Service, Ingress, container port, probes and credential are no longer rendered by
   default.** Before, the chart rendered a gateway Service and (by default) an Ingress routed to a
   port nothing listened on (the rendered config never enabled the gateway), HTTP probes that could
   not succeed, and set the bare `JWT_SECRET` environment variable that nothing reads. Now they exist
   only when `icn.gateway.enabled=true`. A release that relied on the old Ingress (it never worked)
   loses it; one that sets `icn.secrets.jwtSecret` without enabling the gateway no longer renders a
   Secret. Enabling the gateway requires `icn.gateway.bindHost` and a secret of at least 32 bytes.
   With the gateway enabled the probes use the routes the gateway actually serves, `GET /v1/healthz`
   (liveness) and `GET /v1/readyz` (readiness); the old `/health/liveness` and `/health/readiness` do not
   exist. With the gateway disabled no probe is declared, because there is no gateway listener to probe;
   the pod is Ready when its container is running.
5. **The data directory is not on the PVC by default** (unchanged from before, see "Pre-existing
   mismatches" above). Setting `icn.config.dataDir` to another path starts the node with an empty
   data directory there; nothing is migrated.
5. **Explicit administrator values are preserved.** `icn.config.mdnsEnabled`,
   `icn.config.metricsBindAddr`, `icn.config.dataDir` and `icn.config.listenAddr` render into
   `icn.toml` exactly as set (a rendered `mdnsEnabled=true` stays `mdns_enabled = true`). The
   default for mDNS is `false` and is written into the ConfigMap, so a node that relied on LAN
   mDNS discovery must set `icn.config.mdnsEnabled=true` (and needs a CNI that forwards multicast).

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
