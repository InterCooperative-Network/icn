# Appliance LAN profile (`ICN_APPLIANCE_LAN_PROFILE=1`)

Single-origin LAN serving for the **demo-profile** rehearsal appliance. Off by
default; requires `ICN_APPLIANCE_DEMO_PROFILE=1`. Never appropriate for
production or partner deployments — this is the same non-production rehearsal
posture, made reachable from an operator-controlled LAN through exactly one
browser origin.

## What it installs (at image build time)

- **nginx** inside the VM, terminating one origin (`ICN_APPLIANCE_LAN_ORIGIN`,
  e.g. `https://rehearsal.example.internal`) and exposing a **restricted** API
  surface to `127.0.0.1:8080` (the gateway; JWT auth unchanged). The LAN site
  **replaces** the demo profile's proxy site (guest `:8088`), so the VM has one
  listener. Both sites include the same surface, defined once in
  `deploy/appliance/nginx/icn-restricted-surface.inc` (+ the http-level
  `icn-restricted-map.conf`); the LAN templates
  (`nginx-icn-rehearsal-{http,https}.conf.in`) add only their listen, TLS and
  asserted-Host lines:
  - `/v1/health`
  - `POST /v1/auth/challenge`, `POST /v1/auth/verify` (other methods 403)
  - `GET|POST /v1/gov/*`
  - `PUT` on exactly `/v1/gov/domains/{domain}/action-items/{item}/status`
    (member completion; PUT only) and `GET|PUT` on exactly
    `/v1/gov/domains/{domain}/rehearsal/pending-publish/{row}` (organizer row
    detail and edit); each segment must match `[A-Za-z0-9._-]+`, so a domain
    id containing `:` is refused (403) there
  - any other method on `/v1/gov` returns **403**
  - every other `/v1/*` path returns **404**, including `/v1/dev/*`,
    `/v1/commons/*` (the dev standing bootstrap),
    `/v1/ws`, `/v1/metrics`, `/v1/logs` and `/v1/sdis/*`
  - encoded or dot-segment request URIs (`%2f`, `%5c`, `%2e`, `%00`, `%25`,
    `//`, `/./`, `/../`) return **400** before any location matching
  - everything else → `/usr/share/icn/static/web` served as static files
    (the rehearsal landing page and the member shell), so every browser fetch
    is **same-origin**

  No browser request can trigger a seed or mint a DEV/DEMO session (that would
  be remote bootstrap): there is no session endpoint. LAN login uses key-based
  `auth/challenge` + `auth/verify`; a DEV/DEMO session comes only from an
  operator running `sudo icn-demo-session-link` inside the VM.
- a rendered icnd drop-in (`30-lan-origin.conf`) whose `ICN_CORS_ORIGINS` is
  the demo profile's loopback set **plus exactly this one origin**, and which
  sets `GATEWAY_BASE_URL` to that origin
- with an `https` origin: the operator-supplied certificate/key at
  `/etc/icn/tls/rehearsal.{crt,key}` (key mode 600) plus an HTTP→HTTPS
  redirect. Supplying a certificate is the operator's job (internal CA);
  the build never fabricates or disables TLS validation.
- `/etc/icn/lan-profile.env` recording the baked origin (non-secret marker;
  the typed appliance manifest schema is deliberately unchanged).

## Environment contract

| Variable | Required | Meaning |
|---|---|---|
| `ICN_APPLIANCE_LAN_PROFILE` | `1` to enable | opt-in; anything else = profile absent, image byte-identical to plain demo build |
| `ICN_APPLIANCE_LAN_ORIGIN` | yes | exact browser origin, `http(s)://host[:port]` — no path, no wildcard |
| `ICN_APPLIANCE_LAN_TLS_CERT` | if origin is https | PEM certificate (full chain) path on the build host |
| `ICN_APPLIANCE_LAN_TLS_KEY` | if origin is https | PEM private key path on the build host (never committed; never logged) |

## Build-host networking (nginx / qemu-guest-agent installs)

The demo profile **requires nginx already in the base image** (it performs no
networked install and fails the build otherwise), and the LAN profile
apt-installs `nginx,qemu-guest-agent`, which needs working networking inside
the libguestfs appliance unless both are already present. Two independent
failure modes exist:

1. **DNS**: libguestfs (and passt/slirp generally) forwards guest DNS to the
   build host's resolver; a host-local stub (systemd-resolved `127.0.0.53`)
   breaks it. `ICN_APPLIANCE_BUILD_DNS=<resolver-ip>` makes build-image.sh
   resolve the Debian mirror hostnames on the host and pin them into the
   guest's `/etc/hosts` for the build (pins are removed as the last step).
2. **No appliance network at all** (`connect (101: Network is unreachable)` or
   `passt exited with status 1`): the host lacks a usable user-net backend —
   on Ubuntu, `passt` may be missing or AppArmor-confined away from
   libguestfs's runtime directory. If you choose not to change host security
   policy, **pre-stage the packages into the base image** instead (the same
   precedent as the base's `python3-jsonschema` staging): boot a copy of the
   base under plain QEMU with user-net, fix the guest's `/etc/resolv.conf` to
   a reachable resolver, `apt-get install -y nginx qemu-guest-agent`, remove
   any staging SSH key, and power off. Point `ICN_APPLIANCE_BASE_IMAGE` at the
   staged copy; the demo profile's nginx check passes and the LAN profile's
`--install` succeeds offline.

## Single-origin bind posture (nginx is the only LAN path)

The demo profile's binds are already loopback-only, so the LAN profile
re-binds nothing; it swaps the demo proxy site for the LAN site so nginx stays
the sole LAN-reachable HTTP surface:

- **Gateway → `127.0.0.1:8080`** (set by the demo drop-in). The dev gateway
  runs with `ICN_ENABLE_ADMIN_ENDPOINTS=true`, and the dev standing bootstrap
  is mounted only on a loopback bind; a `0.0.0.0` bind on a bridged LAN VM
  would bypass the single-origin proxy and its CORS/Origin controls. nginx
  proxies the restricted surface to `127.0.0.1:8080`.
- **Member-shell static server → `127.0.0.1:8090`** (the demo unit's bind).
  nginx serves the same static tree directly, so this server is not on any
  browser path.
- **One nginx listener.** The LAN site replaces the demo site (guest `:8088`),
  so there is no second proxy listener on the bridged NIC.
- **No session endpoint.** Sessions are minted only by
  `sudo icn-demo-session-link` inside the VM.

This is the CLAUDE.md "never enable a dev posture on a routable bind" rule
applied to the LAN profile.

## What it does NOT change

- No auth or dev-gate semantics change; the gateway's CORS allowlist simply
  gains the one configured origin.
- No public exposure: reachability beyond the VM's own LAN segment remains
  whatever the operator's network policy says. Do not port-forward or tunnel
  this origin to the public internet.
- The origin must use the scheme default port (80/443) — nginx serves only
  those, so the build rejects a non-default explicit port rather than bake an
  unreachable origin into the allowlists.
