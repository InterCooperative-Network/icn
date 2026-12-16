#!/usr/bin/env bash
# Read-only: report, per ICN config file, whether the gateway JWT secret looks exposed.
# Prints ONLY booleans and the file mode. It never prints the secret, any part of it, or the DID.
#
#   usage: gateway-exposure-check.sh /path/to/icn.toml [/path/to/other.toml ...]
#
# Columns:
#   gateway_enabled        gateway.enabled = true
#   bind_loopback          gateway.bind_addr is 127.0.0.0/8, [::1] or localhost  (unset => reported as "unset")
#   secret_present         a non-empty gateway.jwt_secret is written in the file
#   secret_len_ge32        that secret is at least 32 bytes
#   legacy_did_derived     secret starts with "icn-dev-" (the predictable form written by older `icnd --init`)
#   dev_default            secret equals a well-known development constant name pattern ("insecure"/"dev" markers)
#   file_mode              octal permission bits of the file (0600 expected)
#
# A node needs rotation when legacy_did_derived=true. It is urgent when bind_loopback=false.
# A secret supplied by environment variable or secret store is not visible here: "secret_present=false"
# means "not in this file", not "no secret".
set -u
[ "$#" -ge 1 ] || { echo "usage: $0 /path/to/icn.toml [...]" >&2; exit 2; }
printf '%-60s %-8s %-8s %-8s %-8s %-8s %-6s %s\n' file gw_on loopback present len32 legacy devdef mode
for f in "$@"; do
  if [ ! -r "$f" ]; then printf '%-60s %s\n' "$f" "unreadable"; continue; fi
  mode=$(stat -c '%a' "$f" 2>/dev/null || echo '?')
  awk -v f="$f" -v mode="$mode" '
    function trim(s){ gsub(/^[ \t]+|[ \t]+$/,"",s); return s }
    function val(line,   v){ v=line; sub(/^[^=]*=/,"",v); v=trim(v); sub(/[ \t]+#.*$/,"",v); gsub(/^"|"$/,"",v); return v }
    /^\[/ { sec=$0; gsub(/[ \t\[\]]/,"",sec); next }
    sec=="gateway" && /^[ \t]*enabled[ \t]*=/    { en=(val($0)=="true") }
    sec=="gateway" && /^[ \t]*bind_addr[ \t]*=/  { bind=val($0) }
    sec=="gateway" && /^[ \t]*jwt_secret[ \t]*=/ { s=val($0); present=(length(s)>0); len32=(length(s)>=32);
                                                   legacy=(substr(s,1,8)=="icn-dev-");
                                                   devdef=(tolower(s) ~ /insecure|dev-jwt|changeme|change_me/); s="" }
    END {
      lb="unset"
      if (bind!="") { lb=(bind ~ /^127\./ || bind ~ /^\[::1\]/ || bind ~ /^localhost:/) ? "true" : "false" }
      printf "%-60s %-8s %-8s %-8s %-8s %-8s %-6s %s\n", f, (en?"true":"false"), lb, (present?"true":"false"), (len32?"true":"false"), (legacy?"true":"false"), (devdef?"true":"false"), mode
    }' "$f"
done
