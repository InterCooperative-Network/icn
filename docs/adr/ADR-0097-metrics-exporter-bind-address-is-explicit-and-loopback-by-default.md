---
id: "0097"
title: "The metrics exporter bind address is configurable and loopback by default"
status: "proposed"
date: "2026-12-15"
deciders: ["Matt Faherty"]
tags: ["observability", "metrics", "networking", "defaults", "configuration"]
supersedes: []
superseded_by: []
amends: ["ADR-0003"]
implementation_status: "implemented on the proposing branch (not merged): observability.metrics_bind_addr, start_metrics_server(SocketAddr), loopback absent-key default, explicit :: opt-in in the in-repo cross-host manifests."
references:
  - "ADR-0003 (amended: phase 0 'change bind defaults ... to [::]/[::1]' no longer covers the Prometheus exporter)"
  - "ADR-0018 (ADR lifecycle: an amendment is a new ADR with `amends`; the amended ADR becomes `amended` on acceptance)"
  - "docs/design/ipv6-endpoint-sets-design.md (Default Config Changes table, 'Metrics server' row; implementation list row for icn-obs/src/lib.rs)"
  - "docs/reference/config/CONFIGURATION.md (section 3, Observability)"
---

# ADR-0097: The metrics exporter bind address is configurable and loopback by default

## Status

`proposed`. The decision-maker has chosen the direction (loopback when the key is absent, explicit opt-in for exposure); this record has not been accepted by a decider. Per ADR-0018 and `template.md`, ADR-0003 stays `accepted` until this ADR is accepted, and only then flips to `amended`.

The number 0097 is PROVISIONAL: it is the next number above every ADR number visible locally when this was written (0095 and 0096 are used by other unmerged ADR work). The ADR owner assigns the final number at merge; renumber this file and its references then.

## Context

ADR-0003 phase 0 moved bind defaults to `[::]` / `[::1]`, and the design document `docs/design/ipv6-endpoint-sets-design.md` lists "Metrics server `0.0.0.0:<port>` -> `[::]:<port>`" (and the health server likewise). The implementation hard-codes `[::]:<port>` in `icn-obs/src/lib.rs`; only the port is configurable. The Prometheus exporter is unauthenticated plain HTTP and answers every path, so a node whose operator expects it to be loopback-only (the gateway and RPC defaults are loopback) publishes operational telemetry on every interface.

## Decision

1. New optional key `observability.metrics_bind_addr`: an IP literal (not a host name, not `IP:PORT`). The port stays in `observability.metrics_port`.
2. When the key is absent the exporter binds `127.0.0.1` (IPv4 loopback, which exists on every host). An explicit address is honoured exactly: `::` reproduces the previous dual-stack wildcard bind, `0.0.0.0` is the IPv4 wildcard, `::1` is IPv6 loopback, or a specific interface address.
3. An explicit wildcard address produces a `validate()` warning. No new CLI flag and no environment variable.
4. `icn_obs::start_metrics_server` takes a `SocketAddr`; no port-only wrapper preserving the old wildcard exists.
5. In-repo manifests that rely on scraping across hosts, pods or containers carry an explicit `metrics_bind_addr = "::"` (exact parity with the previous bind).
6. In-repo configuration that is generated or shipped states its posture explicitly rather than inheriting it. `icnctl init-coop` writes `metrics_bind_addr = "127.0.0.1"` next to `metrics_port` and `mdns_enabled = false`, with comments on how to opt in. The example templates (`icn.toml.example` and `icn-minimal.toml.example`) set `mdns_enabled = false` and keep the metrics key as a commented loopback hint, since an ordinary node scrapes nothing. The Helm chart renders a ConfigMap whose `metrics_bind_addr` comes from `icn.config.metricsBindAddr` (default loopback) and renders the `prometheus.io/*` annotations, the metrics `containerPort` and the metrics Service only when that value is not loopback. The compose stack in `deploy/compose` mounts an `icn.toml` with `metrics_bind_addr = "0.0.0.0"` for its Prometheus container and publishes 9100 to the host loopback only; the development compose file does not publish 9100. Configs that deliberately rely on LAN discovery (the multi-node test and demo clusters in `config/`) keep `mdns_enabled = true` with a comment saying so and where the multicast boundary is.

This narrows ADR-0003's phase-0 default for one listener. It does not change ADR-0003's dual-stack transport, endpoint sets or QUIC defaults, and it leaves the health server row untouched (`start_monitoring_server` has no caller).

## Consequences

- A node that scrapes across hosts and has no explicit address stops being scraped until it gains one line (a loud failure: Prometheus target down).
- An older binary reading a newer config ignores the key and keeps the wildcard bind (the config structs do not deny unknown fields).
- A typo in the key name is silently ignored and the loopback default applies; the effective address is logged at startup.
- On an IPv6-disabled host an explicit `::` or `::1` fails to bind and installs no recorder (existing exporter behaviour); `0.0.0.0` avoids it.

## Alternatives Considered

| Alternative | Why not |
|---|---|
| Keep the wildcard when the key is absent, warn, flip later | Leaves every existing config exposed for a release; decided against by the operator. |
| Use the exporter's `allowed_addresses` filter | The socket would remain open on all interfaces. |
| `IP:PORT` in one key | Two sources of truth for the port. |
| `[::1]` as the loopback default | Fails to bind on hosts without IPv6. |
