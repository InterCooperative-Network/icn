# ICN appliance restricted proxy surface (server{} level). Single source of the
# allowlist for every in-VM proxy site: the demo-profile site
# (icn-demo-site.conf) and the LAN rehearsal sites
# (deploy/appliance/lan/nginx-icn-rehearsal-{http,https}.conf.in). Installed to
# /etc/nginx/icn/icn-restricted-surface.inc by build-image.sh. Requires
# icn-restricted-map.conf at http{} level for $icn_bad_uri.
#
# The including server{} must itself set `proxy_set_header Host <fixed>;` (an
# asserted, never caller-relayed authority; #2569) BEFORE this include. All
# proxy_set_header directives below and that one live at server level, and no
# location sets its own, so every proxied location inherits the full set.
#
# RESTRICTED SURFACE.
# Only the member-shell surface WITHOUT dev authority reaches the gateway. No
# /v1/dev/* (a browser-reachable session mint = remote-triggered bootstrap), no
# /v1/commons/* (bootstrap-standing), no dashboard/pilot-ui/admin/metrics
# surfaces, no WebSocket. The raw-URI guard below runs before any location is
# selected; exactly what it refuses (path AND query, fail-closed) is listed in
# icn-restricted-map.conf.
if ($icn_bad_uri) { return 400; }

proxy_http_version 1.1;
# Assert the scheme from nginx's own connection state: the upstream hop is
# plaintext loopback, so without this anything reading forwarded proto would
# conclude "http" even behind TLS.
proxy_set_header X-Forwarded-Proto $scheme;
# The gateway trusts loopback to assert forwarding metadata, so this proxy MUST
# assert it. $proxy_add_x_forwarded_for appends the address nginx actually saw;
# the gateway reads the rightmost untrusted hop, discarding anything the caller
# prepended. Omitting this line forwards a caller-supplied header verbatim and
# launders it through the trust gate (#2567).
proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;

location ^~ /v1/dev/         { return 404; }
location ^~ /v1/commons/     { return 404; }
location ^~ /v1/ws           { return 404; }
location ^~ /v1/metrics      { return 404; }
location ^~ /v1/logs         { return 404; }
location ^~ /v1/sdis/        { return 404; }

location = /v1/health         { limit_except GET { deny all; } proxy_pass http://127.0.0.1:8080; }   # GET (and HEAD) only
location = /v1/auth/challenge { limit_except POST { deny all; } proxy_pass http://127.0.0.1:8080; }
location = /v1/auth/verify    { limit_except POST { deny all; } proxy_pass http://127.0.0.1:8080; }
# PUT allowances: exactly two member-shell
# routes, as anchored top-level regex locations, one path component per segment
# ([A-Za-z0-9._-]+: no '/', no '%', no ':'). They are reached because the generic
# /v1/gov/ block below is a PLAIN prefix (a `^~` prefix would stop regex
# evaluation). The ^~ deny prefixes above (/v1/dev/, /v1/commons/, ...) still win
# for their paths, and none overlaps /v1/gov/. Regexes match the decoded,
# normalized $uri; the $icn_bad_uri guard (server level, before any location)
# has already returned 400 for %2f/%5c/%2e/%00/%25, `//`, a raw `#`, and any
# whole `.`/`..` path segment (including one directly before `?`). `\z`
# (absolute end) rather than `$`, so a decoded trailing newline cannot satisfy
# the anchor; such a URI falls through to the generic block (PUT -> 403).
#
# (1) member action-item completion — shell.js: PUT .../action-items/{id}/status.
#     The shell never GETs or POSTs this exact path: PUT only.
location ~ ^/v1/gov/domains/[A-Za-z0-9._-]+/action-items/[A-Za-z0-9._-]+/status\z {
    limit_except PUT { deny all; }
    proxy_pass http://127.0.0.1:8080;
}
# (2) organizer pending-publish row — shell.js orgRowPath(rowId) with no suffix;
#     apps/governance/src/http/rehearsal.rs resource
#     "/domains/{domain_id}/rehearsal/pending-publish/{row_id}" (.get + .put).
#     The shell GETs this path (row detail) and PUTs it (edit): GET|PUT.
location ~ ^/v1/gov/domains/[A-Za-z0-9._-]+/rehearsal/pending-publish/[A-Za-z0-9._-]+\z {
    limit_except GET PUT { deny all; }
    proxy_pass http://127.0.0.1:8080;
}
# Every other /v1/gov path: GET|POST only (PUT/DELETE/... -> 403).
location /v1/gov/             { limit_except GET POST { deny all; } proxy_pass http://127.0.0.1:8080; }
location ^~ /v1/              { return 404; }   # every other API path: not part of the restricted surface

# Landing page is the front door.
location = / {
    return 302 /rehearsal-landing/;
}

# Static: rehearsal landing + member shell + fixture pack.
location / {
    try_files $uri $uri/ =404;
}
