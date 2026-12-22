#!/usr/bin/env bash
# Regression check for run.sh's fail-closed node-config handling (no real icnd, no network, loopback ports unused).
# Each fake `icnd --init` leaves the data dir in a state run.sh must REFUSE to launch from.
set -u
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
T="$(mktemp -d)"; fail=0
trap 'rm -r -- "$T"' EXIT
mk_fake() { # $1=name $2=body
  printf '#!/usr/bin/env bash\ndd=""; gp=""; while [ $# -gt 0 ]; do case "$1" in --data-dir) dd="$2"; shift;; --init-gossip-port) gp="$2"; shift;; esac; shift; done\n%s\nexit 0\n' "$2" > "$T/$1"; chmod +x "$T/$1"
}
mk_fake missing-config ':'
mk_fake good-config '[ -n "$dd" ] && printf "listen_addr = \"127.0.0.1:%s\"\n" "$gp" > "$dd/icn.toml"'
mk_fake unexpected-addr '[ -n "$dd" ] && printf "listen_addr = \"10.9.9.9:%s\"\n" "$gp" > "$dd/icn.toml"'
declare -A want=([missing-config]="node init did not write" [unexpected-addr]="gossip listen_addr is not loopback")
for name in missing-config unexpected-addr; do
  out="$(ICN_PASSPHRASE=test-only DOGFOOD_OUT_DIR="$T/out-$name" GW_PORT=18961 GOSSIP_PORT=18962 ICND="$T/$name" ICNCTL=/bin/true bash "$HERE/run.sh" --fresh 2>&1)"; rc=$?
  if [ "$rc" -ne 0 ] && grep -q "^ERROR: ${want[$name]}" <<<"$out" && ! grep -q 'started identity-backed local gateway' <<<"$out"; then echo "PASS $name (refused, rc=$rc)"; else echo "FAIL $name (rc=$rc)"; fail=1; fi
done
# Positive control: a correct loopback config must get PAST both fail-closed checks (it then stops later, at the
# gateway health wait, because the fake icnd serves nothing). Without this, a run.sh that refuses everything passes above.
out="$(ICN_PASSPHRASE=test-only DOGFOOD_OUT_DIR="$T/out-good" GW_PORT=18963 GOSSIP_PORT=18964 ICND="$T/good-config" ICNCTL=/bin/true bash "$HERE/run.sh" 2>&1)"; rc=$?
if grep -q 'started identity-backed local gateway' <<<"$out" && ! grep -q 'node init did not write' <<<"$out" && ! grep -q 'gossip listen_addr is not loopback' <<<"$out"; then echo "PASS good-config (control: passes both checks, rc=$rc from a later step)"; else echo "FAIL good-config (control)"; fail=1; fi
exit $fail
