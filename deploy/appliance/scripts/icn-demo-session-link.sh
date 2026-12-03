#!/usr/bin/env bash
# ============================================================================
# icn-demo-session-link — mint a DEV/DEMO browser session by a LOCAL operator
# action inside the appliance VM, and print the link + credential to use.
# ----------------------------------------------------------------------------
# DEMO PROFILE ONLY. Installed by build-image.sh when
# ICN_APPLIANCE_DEMO_PROFILE=1. Run as root inside the appliance VM:
#
#     sudo icn-demo-session-link                          # member session
#     sudo icn-demo-session-link --role organizer         # organizer session
#     sudo icn-demo-session-link --role organizer --fresh # start a NEW rehearsal
#     sudo icn-demo-session-link [...] --port 18080       # host port of the proxy
#     sudo icn-demo-session-link [...] --json             # machine-readable
#
# This replaces the former browser launcher (POST /v1/dev/demo/session on a
# loopback sidecar). A session mint seeds the node and uses dev-gated
# authority, so it must never be triggerable from a browser or any remote
# request: the only way to get a session is a person with a shell on this VM
# running this command. Nothing listens for it; nothing proxies to it.
#
# What it does: refuses unless icnd runs with the explicit DEV/DEMO posture,
# runs the FIXED `icn-demo-seed --session <role> [--fresh] --json` against this
# VM's own gateway on 127.0.0.1:8080, fails if the standing bootstrap did not
# succeed, and prints:
#   - the member-shell link on the in-VM proxy origin (no secret in it), and
#   - the short-lived, role-scoped session credential to paste into the page.
# The credential is deliberately NOT put in the URL: the shell never takes a
# credential from a URL (browser history would keep it).
#
# The printed credential is a LOCAL DEV credential for this disposable VM.
# Treat it as you would the terminal it is printed in.
# ============================================================================
set -euo pipefail

log()   { printf '[icn-demo-session-link] %s\n' "$*" >&2; }
fatal() { printf '[icn-demo-session-link] ERROR: %s\n' "$*" >&2; exit 1; }

ROLE="member"
FRESH=0
JSON_OUT=0
PORT="18080"
SEED="${ICN_DEMO_SEED_BIN:-/usr/local/sbin/icn-demo-seed}"

while [ $# -gt 0 ]; do
  case "$1" in
    --role) shift; ROLE="${1:-}"; [ $# -gt 0 ] && shift ;;
    --role=*) ROLE="${1#--role=}"; shift ;;
    --fresh) FRESH=1; shift ;;
    --json) JSON_OUT=1; shift ;;
    --port) shift; PORT="${1:-}"; [ $# -gt 0 ] && shift ;;
    --port=*) PORT="${1#--port=}"; shift ;;
    -h|--help) sed -n '2,30p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) fatal "unknown argument: $1 (usage: icn-demo-session-link [--role member|organizer] [--fresh] [--port N] [--json])" ;;
  esac
done

case "$ROLE" in
  member|organizer) ;;
  *) fatal "unknown --role '$ROLE' (allowed: member, organizer)" ;;
esac
if [ "$FRESH" = 1 ] && [ "$ROLE" != "organizer" ]; then
  fatal "--fresh requires --role organizer (reset is an organizer act)"
fi
if ! [[ "$PORT" =~ ^[0-9]{1,5}$ ]] || [ "$PORT" -lt 1 ] || [ "$PORT" -gt 65535 ]; then
  fatal "--port must be a TCP port number (got '$PORT')"
fi
[ "$(id -u)" = 0 ] || fatal "run as root (sudo): the seed reads the per-instance gateway secret"
[ -x "$SEED" ] || fatal "icn-demo-seed not found at $SEED (is this a demo-profile image?)"

# DEV/DEMO posture check, read from the running icnd unit — the same double
# gate the gateway enforces (explicit admin opt-in AND test|rehearsal posture).
ICND_ENV="$(systemctl show icnd.service -p Environment --value 2>/dev/null || true)"
case " $ICND_ENV " in
  *" ICN_ENABLE_ADMIN_ENDPOINTS=true "*) ;;
  *) fatal "icnd is not running with ICN_ENABLE_ADMIN_ENDPOINTS=true; this is not a DEV/DEMO posture" ;;
esac
case " $ICND_ENV " in
  *" ICN_GOVERNANCE_BUILD_MODE=rehearsal "*|*" ICN_GOVERNANCE_BUILD_MODE=test "*) ;;
  *) fatal "icnd's ICN_GOVERNANCE_BUILD_MODE is not test or rehearsal; refusing" ;;
esac

SEED_ARGS=(--session "$ROLE")
[ "$FRESH" = 1 ] && SEED_ARGS+=(--fresh)
SEED_ARGS+=(--json)

SEED_OUT="$("$SEED" "${SEED_ARGS[@]}")" || fatal "icn-demo-seed ${SEED_ARGS[*]} failed (see its messages above)"

# Parse with python3 (no jq on the image). The credential goes to stdout only.
PARSE_PY="$(cat <<'PYEOF'
import json, sys
role, port, json_out = sys.argv[1], sys.argv[2], sys.argv[3] == "1"
try:
    seed = json.loads(sys.stdin.read())
except Exception:
    sys.stderr.write("[icn-demo-session-link] ERROR: seed output is not JSON\n"); sys.exit(1)
note = seed.get("standing_note", "")
if note != "bootstrap-standing: ok":
    sys.stderr.write("[icn-demo-session-link] ERROR: standing bootstrap degraded: %s\n" % note); sys.exit(1)
jwt = str(seed.get("jwt") or "")
if not jwt:
    sys.stderr.write("[icn-demo-session-link] ERROR: seed returned no session credential\n"); sys.exit(1)
query = "mode=live&demo=launcher" + ("&surface=organizer" if role == "organizer" else "")
url = "http://localhost:%s/member-shell/?%s" % (port, query)
if json_out:
    print(json.dumps({"role": role, "url": url, "jwt": jwt,
                      "domain": seed.get("domain", ""), "standing_note": note}))
else:
    print("ICN DEV/DEMO %s session — fictional data, local dev node, not production." % role)
    print("1. On the machine whose 127.0.0.1:%s reaches this VM's proxy, open:" % port)
    print("     " + url)
    print("2. Paste this session credential into the page's credential field:")
    print("     " + jwt)
    print("The credential is short-lived and role-scoped. It is not in the link on purpose.")
PYEOF
)"
python3 -I -c "$PARSE_PY" "$ROLE" "$PORT" "$JSON_OUT" <<<"$SEED_OUT"
