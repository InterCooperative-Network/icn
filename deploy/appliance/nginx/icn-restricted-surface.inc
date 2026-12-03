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
# surfaces, no WebSocket. Raw-URI tricks are refused before any matching.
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

location = /v1/health         { proxy_pass http://127.0.0.1:8080; }
location = /v1/auth/challenge { limit_except POST { deny all; } proxy_pass http://127.0.0.1:8080; }
location = /v1/auth/verify    { limit_except POST { deny all; } proxy_pass http://127.0.0.1:8080; }
location ^~ /v1/gov/          { limit_except GET POST { deny all; } proxy_pass http://127.0.0.1:8080; }
location ^~ /v1/              { return 404; }   # every other API path: not part of the restricted surface

# Landing page is the front door.
location = / {
    return 302 /rehearsal-landing/;
}

# Static: rehearsal landing + member shell + fixture pack.
location / {
    try_files $uri $uri/ =404;
}
