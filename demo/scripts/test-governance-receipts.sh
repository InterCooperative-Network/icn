#!/usr/bin/env bash
# demo/scripts/test-governance-receipts.sh
#
# Offline tests for the governance and receipt demo path (reseed, flow-1,
# flow-2, flow-4). Runs without network access and without a cluster.
#
# curl, kubectl and sleep are replaced by shims on PATH. The shims talk to a
# small in-memory gateway whose state lives in a temporary directory. Any
# request outside the four demo gateway ports, any kubectl call the tests do
# not expect, and any read of the unfiltered receipt listing is logged and
# fails the test.
#
# Usage: bash demo/scripts/test-governance-receipts.sh
# Exit:  0 when every assertion passes, 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK="$(mktemp -d)"
if [ -n "${KEEP_WORK:-}" ]; then
  echo "keeping work dir: $WORK"
else
  trap 'rm -rf "$WORK"' EXIT
fi

PASS=0
FAIL=0
pass() { echo "  PASS: $*"; PASS=$((PASS + 1)); }
fail() { echo "  FAIL: $*"; FAIL=$((FAIL + 1)); }

# ---------------------------------------------------------------------------
# Fake gateway, used for both the curl and kubectl shims
# ---------------------------------------------------------------------------
cat > "$WORK/fake_gateway.py" <<'PY'
"""In-memory stand-in for the four ICN demo gateways and kubectl.

Only the routes the demo scripts use are implemented. Behaviour follows the
gateway handlers as read from source: receipt reads need settlements:read, are
scoped to the caller's cooperative id, and hide foreign or missing receipts
behind 404. Governance lists are paginated (default 20, max 100).
Domain reads nest the rules under config.params, as GovernanceParams does.
"""
import base64, hashlib, json, os, sys
from urllib.parse import urlsplit, parse_qs

STATE = os.environ["FAKE_STATE"]
LOG = os.environ["FAKE_LOG"]
GATEWAY_PORTS = {"18081", "18082", "18083", "18084"}


def load():
    if not os.path.exists(STATE):
        return {"domains": [], "proposals": [], "coops": {}, "receipts": {},
                "counter": 0, "faults": {}, "initialized": False}
    with open(STATE, encoding="utf-8") as fh:
        return json.load(fh)


def save(st):
    tmp = STATE + ".tmp"
    with open(tmp, "w", encoding="utf-8") as fh:
        json.dump(st, fh)
    os.replace(tmp, STATE)


def log(line):
    with open(LOG, "a", encoding="utf-8") as fh:
        fh.write(line + "\n")


def b64url(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def decode_token(auth):
    if not auth or not auth.startswith("Bearer "):
        return None
    token = auth[len("Bearer "):]
    parts = token.split(".")
    if len(parts) != 3 or not token.startswith("eyJ"):
        return None
    payload = parts[1] + "=" * (-len(parts[1]) % 4)
    try:
        return json.loads(base64.urlsafe_b64decode(payload))
    except ValueError:
        return None


def paginate(items, query, st):
    try:
        limit = int(query.get("limit", ["20"])[0])
    except ValueError:
        limit = 20
    limit = max(1, min(100, limit))
    cursor = query.get("cursor", [""])[0]
    offset = int(cursor.split(":", 1)[1]) if cursor.startswith("offset:") else 0
    page_no = offset // limit + 1
    fault = st["faults"].get("list_fail")
    if fault and fault["path"] in query.get("__path", [""])[0] and page_no == fault["page"]:
        if fault.get("empty_body"):
            return 200, None
        return fault["status"], {"error": "injected list failure"}
    page = items[offset:offset + limit]
    more = offset + len(page) < len(items)
    pag = {"count": len(page), "has_more": more, "total": len(items)}
    if more:
        pag["cursor"] = "offset:%d" % (offset + len(page))
    return 200, {"data": page, "pagination": pag, "meta": {}}


def domain_json(d):
    return {"id": d["id"], "name": d["name"],
            "config": {"params": {
                "quorum_percentage": d["quorum_percent"],
                "approval_threshold_percentage": d["approval_percent"]}},
            "members": d.get("members", []), "created_at": d["created_at"]}


def route(method, path, query, body, token, st):
    if path == "/v1/health":
        return 200, {"status": "ok"}
    if path == "/v1/federation/status":
        return 200, {"initialized": st["initialized"]}
    if path == "/v1/federation/init":
        st["initialized"] = True
        return 200, {"initialized": True}
    if path.startswith("/v1/members/") and method == "PUT":
        return 200, {"ok": True}
    if path == "/v1/coops" and method == "POST":
        st["coops"][body["id"]] = {"name": body.get("name", "")}
        return 201, {"id": body["id"]}
    if path.startswith("/v1/coops/") and method == "GET":
        cid = path.split("/")[3]
        if cid in st["coops"]:
            return 200, {"id": cid, **st["coops"][cid]}
        return 404, {"error": "no such coop"}

    if path == "/v1/gov/domains" and method == "GET":
        return paginate([domain_json(d) for d in st["domains"]], query, st)
    if path == "/v1/gov/domains" and method == "POST":
        if st["faults"].get("domain_post"):
            return int(st["faults"]["domain_post"]), {"error": "injected create failure"}
        if any(d["id"] == body.get("id") for d in st["domains"]):
            return 500, {"error": "Domain already exists"}
        dom = {"id": body["id"], "name": body["name"],
               "quorum_percent": body["quorum_percent"],
               "approval_percent": body["approval_percent"],
               "members": body.get("members", []),
               "created_at": st["counter"]}
        st["counter"] += 1
        st["domains"].append(dom)
        return 201, domain_json(dom)

    if path == "/v1/gov/proposals" and method == "GET":
        return paginate([proposal_json(p) for p in st["proposals"]], query, st)
    if path == "/v1/gov/proposals" and method == "POST":
        dom_id = body.get("domain_id")
        if not any(d["id"] == dom_id for d in st["domains"]):
            return 404, {"error": "no such domain"}
        if token and token.get("coop_id") != dom_id:
            return 403, {"error": "proposer has no standing in this domain"}
        prop = {"id": "p-%d" % st["counter"], "domain_id": dom_id,
                "title": body["title"], "description": body.get("description", ""),
                "state": "Draft", "created_at": st["counter"]}
        st["counter"] += 1
        st["proposals"].append(prop)
        return 201, proposal_json(prop)

    if path.startswith("/v1/gov/proposals/"):
        parts = path.split("/")
        pid = parts[4]
        action = parts[5] if len(parts) > 5 else ""
        prop = next((p for p in st["proposals"] if p["id"] == pid), None)
        if prop is None:
            return 404, {"error": "no such proposal"}
        if action == "" and method == "GET":
            return 200, proposal_json(prop)
        if action == "open" and method == "POST":
            if prop["state"] != "Draft":
                return 409, {"error": "not a draft"}
            prop["state"] = {"Open": {"opened_at": st["counter"]}}
            st["counter"] += 1
            return 200, proposal_json(prop)
        if action == "vote" and method == "POST":
            if not isinstance(prop["state"], dict) or "Open" not in prop["state"]:
                return 409, {"error": "proposal not open for voting"}
            prop.setdefault("votes", []).append(body.get("choice"))
            return 200, proposal_json(prop)
        if action == "tally" and method == "GET":
            votes = prop.get("votes", [])
            return 200, {"for_votes": votes.count("for"),
                         "against_votes": votes.count("against"),
                         "total_votes": len(votes)}
        if action == "close" and method == "POST":
            if not isinstance(prop["state"], dict) or "Open" not in prop["state"]:
                return 409, {"error": "proposal not open"}
            votes = prop.get("votes", [])
            if votes.count("for") > 0:
                prop["state"] = {"Accepted": {"closed_at": st["counter"]}}
                dh = hashlib.sha256((pid + "|" + prop["domain_id"]).encode()).digest()
                prop["decision_hash"] = list(dh)
                st["receipts"][dh.hex()] = {"proposal_id": pid,
                                            "domain_id": prop["domain_id"],
                                            "allocations": [], "intents": []}
            else:
                prop["state"] = {"Rejected": {"closed_at": st["counter"]}}
            st["counter"] += 1
            return 200, proposal_json(prop)
        if action == "proof" and method == "GET":
            mode = st["faults"].get("proof", "ok")
            if mode == "ok" and isinstance(prop["state"], dict) and "Accepted" in prop["state"]:
                # Mirrors get_proof: a proof exists only with attestations whose
                # decision_hash equals the receipt's. Outcome is snake_case.
                return 200, {"receipt": {"proposal_id": pid, "domain_id": prop["domain_id"],
                                         "outcome": "accepted",
                                         "decision_hash": prop["decision_hash"]},
                             "attestations": [{"decision_hash": prop["decision_hash"],
                                               "signer_did": "did:fake:signer",
                                               "timestamp": 0, "signature": "fake"}]}
            if mode == "ok":
                return 404, {"error": "No proof found for proposal"}
            if mode == "mismatch":
                return 200, {"receipt": {"proposal_id": "p-other", "domain_id": prop["domain_id"],
                                         "decision_hash": prop.get("decision_hash", [])},
                             "attestations": []}
            if mode == "malformed":
                return 200, {"unexpected": True}
            if mode == "empty":
                return 200, None
            return int(mode), {"error": "injected " + mode}
        return 404, {"error": "unhandled proposal route"}

    if path == "/v1/receipts/chain" and method == "GET":
        if token is None:
            return 401, {"error": "missing bearer token"}
        if "settlements:read" not in token.get("scopes", []):
            return 403, {"error": "settlements:read required"}
        dh = query.get("decision_hash", [""])[0]
        mode = st["faults"].get("chain", "ok")
        if mode not in ("ok", "records", "empty", "mismatch"):
            return int(mode), {"error": "injected " + mode}
        rec = st["receipts"].get(dh)
        if rec is None or rec["domain_id"] != token.get("coop_id"):
            return 404, {"error": "not found"}
        if mode == "mismatch":
            return 200, {"decisionHash": "0" * 64, "allocations": [], "intents": []}
        allocs = [{"decisionHash": dh, "intentCount": 1}] if mode == "records" else []
        intents = [{"decisionHash": dh, "amount": 880}] if mode == "records" else []
        return 200, {"decisionHash": dh, "allocations": allocs, "intents": intents}

    if path == "/v1/receipts/allocations":
        log("UNFILTERED_RECEIPT_READ %s" % path)
        return 404, {"error": "fake: unfiltered receipt listing is not expected"}
    return 404, {"error": "unhandled in fake gateway: " + path}


def proposal_json(p):
    out = {k: v for k, v in p.items() if k != "votes"}
    return out


def curl_main(argv):
    out_file = None
    write_fmt = ""
    method = "GET"
    headers = {}
    data = None
    url = None
    i = 0
    while i < len(argv):
        a = argv[i]
        if a == "-o":
            out_file = argv[i + 1]; i += 2; continue
        if a == "-w":
            write_fmt = argv[i + 1]; i += 2; continue
        if a == "-X":
            method = argv[i + 1]; i += 2; continue
        if a == "-H":
            k, _, v = argv[i + 1].partition(":")
            headers[k.strip()] = v.strip(); i += 2; continue
        if a == "-d":
            data = argv[i + 1]; i += 2; continue
        if a in ("--connect-timeout", "--max-time"):
            i += 2; continue
        if a.startswith("-"):
            i += 1; continue
        url = a; i += 1
    parts = urlsplit(url)
    port = str(parts.port or "")
    path = parts.path
    query = parse_qs(parts.query)
    query["__path"] = [path]
    st = load()

    if port not in GATEWAY_PORTS:
        log("UNKNOWN_HOST %s" % url)
        sys.stdout.write("000")
        return 7

    for needle in st["faults"].get("transport", []):
        if needle in path:
            log("TRANSPORT %s %s" % (method, path))
            sys.stdout.write("000")
            return 7

    token = decode_token(headers.get("Authorization"))
    body = None
    if data is not None:
        try:
            body = json.loads(data)
        except ValueError:
            body = {}
    if path.startswith("/v1/gov/") or path.startswith("/v1/receipts/"):
        if not headers.get("Authorization") and path != "/v1/health":
            status, resp = 401, {"error": "missing bearer token"}
            token_coop = "-"
        elif headers.get("Authorization") and token is None:
            status, resp = 401, {"error": "token not accepted"}
            token_coop = "-"
        else:
            token_coop = token.get("coop_id", "-") if token else "-"
            status, resp = route(method, path, query, body or {}, token, st)
    else:
        token_coop = token.get("coop_id", "-") if token else "-"
        status, resp = route(method, path, query, body or {}, token, st)
    save(st)
    log("%s %s coop=%s status=%s" % (method, path + ("?" + parts.query if parts.query else ""),
                                     token_coop, status))
    if out_file:
        with open(out_file, "w", encoding="utf-8") as fh:
            if resp is not None:
                fh.write(json.dumps(resp))
    sys.stdout.write(str(status) if "%{http_code}" in write_fmt else "")
    return 0


def kubectl_main(argv):
    st = load()
    if argv and argv[0] == "port-forward":
        return 0
    if argv[:2] == ["get", "secret"]:
        sys.stdout.write(base64.b64encode(b"testpass").decode())
        return 0
    if argv and argv[0] == "exec":
        joined = " ".join(argv)
        if "auth token" in joined:
            coop = argv[argv.index("--coop-id") + 1]
            scopes = argv[argv.index("--scopes") + 1].split(",")
            header = b64url(json.dumps({"alg": "none", "typ": "JWT"}).encode())
            payload = b64url(json.dumps({"coop_id": coop, "scopes": scopes,
                                         "sub": "did:icn:test"}).encode())
            print("token: %s.%s.sig" % (header, payload))
            return 0
        if "trust add" in joined:
            log("KUBECTL trust-add")
            return 0
    log("UNHANDLED_KUBECTL %s" % " ".join(argv))
    sys.stderr.write("fake kubectl: unexpected call\n")
    return 1


if __name__ == "__main__":
    if sys.argv[1] == "--kubectl":
        sys.exit(kubectl_main(sys.argv[2:]))
    sys.exit(curl_main(sys.argv[1:]))
PY

mkdir -p "$WORK/bin" "$WORK/tmp"
cat > "$WORK/bin/curl" <<SH
#!/usr/bin/env bash
exec python3 "$WORK/fake_gateway.py" "\$@"
SH
cat > "$WORK/bin/kubectl" <<SH
#!/usr/bin/env bash
exec python3 "$WORK/fake_gateway.py" --kubectl "\$@"
SH
cat > "$WORK/bin/sleep" <<'SH'
#!/usr/bin/env bash
exit 0
SH
chmod +x "$WORK/bin/"*

export FAKE_LOG="$WORK/requests.log"
export FAKE_STATE="$WORK/state.json"

# Each scenario gets a fresh state and request log.
reset_state() {
  rm -f "$FAKE_STATE" "$FAKE_LOG" "$WORK/tmp/"* 2>/dev/null || true
  : > "$FAKE_LOG"
}

# set_fault <key> <json-value>
set_fault() {
  python3 - "$FAKE_STATE" "$1" "$2" <<'PY'
import json, os, sys
path, key, raw = sys.argv[1], sys.argv[2], sys.argv[3]
st = json.load(open(path)) if os.path.exists(path) else {
    "domains": [], "proposals": [], "coops": {}, "receipts": {},
    "counter": 0, "faults": {}, "initialized": False}
st["faults"][key] = json.loads(raw)
json.dump(st, open(path, "w"))
PY
}

# seed_state <python-snippet> : mutate state before a run
seed_state() {
  python3 - "$FAKE_STATE" <<PY
import json, os, sys
path = sys.argv[1]
st = json.load(open(path)) if os.path.exists(path) else {
    "domains": [], "proposals": [], "coops": {}, "receipts": {},
    "counter": 0, "faults": {}, "initialized": False}
$1
json.dump(st, open(path, "w"))
PY
}

# state_query <python-expression-over-st> : prints the result
state_query() {
  python3 - "$FAKE_STATE" "$1" <<'PY'
import json, sys
st = json.load(open(sys.argv[1]))
print(eval(sys.argv[2], {"st": st}))
PY
}

# count_requests <regex> : number of request-log lines matching
count_requests() {
  grep -cE "$1" "$FAKE_LOG" 2>/dev/null || true
}

# run_script <name> [args...] : runs a demo script under the shims
run_script() {
  local name="$1"; shift
  PATH="$WORK/bin:$PATH" TMPDIR="$WORK/tmp" PRESENTER_MODE="" \
    bash "$SCRIPT_DIR/$name" "$@" > "$WORK/out.txt" 2>&1
  return $?
}

assert_true() { # <description> <command...>
  local desc="$1"; shift
  if "$@"; then pass "$desc"; else fail "$desc"; fi
}

assert_no_text() { # <description> <pattern> <file>
  if grep -qE "$2" "$3"; then fail "$1 (found: $2)"; else pass "$1"; fi
}

assert_text() { # <description> <pattern> <file>
  if grep -qE "$2" "$3"; then pass "$1"; else fail "$1 (missing: $2)"; fi
}

echo "=== Governance receipt demo: offline tests ==="

# ---------------------------------------------------------------------------
echo
echo "--- Reseed: first run creates cooperative domains and the Q1 pre-seed ---"
reset_state
run_script reseed-federation-demo.sh; RC=$?
assert_true "first reseed exits 0" [ "$RC" -eq 0 ]
assert_true "BrightWorks cooperative domain uses the cooperative id" \
  [ "$(state_query "any(d['id']=='brightworks-cooperative' for d in st['domains'])")" = "True" ]
assert_true "Harbor cooperative domain uses the cooperative id" \
  [ "$(state_query "any(d['id']=='harbor-homes-cooperative' for d in st['domains'])")" = "True" ]
assert_true "legacy BrightWorks domain kept" \
  [ "$(state_query "any(d['id']=='brightworks-governance' for d in st['domains'])")" = "True" ]
assert_true "legacy Harbor domain kept" \
  [ "$(state_query "any(d['id']=='harborhomes-governance' for d in st['domains'])")" = "True" ]
assert_true "exactly one open Q1 pre-seed in the BrightWorks cooperative domain" \
  [ "$(state_query "len([p for p in st['proposals'] if p['domain_id']=='brightworks-cooperative' and p['title'].startswith('Q1 2026 patronage distribution')])")" = "1" ]
assert_true "Harbor cooperative domain created with the Harbor cooperative rules (51/60)" \
  [ "$(state_query "[d['quorum_percent'] for d in st['domains'] if d['id']=='harbor-homes-cooperative'][0]")" = "51" ]
assert_true "BrightWorks cooperative domain created with 60/67" \
  [ "$(state_query "[d['approval_percent'] for d in st['domains'] if d['id']=='brightworks-cooperative'][0]")" = "67" ]
assert_no_text "no unfiltered receipt read in reseed" "UNFILTERED_RECEIPT_READ" "$FAKE_LOG"
assert_no_text "no unexpected host or kubectl call in reseed" "UNKNOWN_HOST|UNHANDLED_KUBECTL" "$FAKE_LOG"

echo
echo "--- Reseed: repeat run changes nothing ---"
BEFORE="$(python3 -c "import json;print(json.dumps(json.load(open('$FAKE_STATE'))['domains'])+json.dumps(json.load(open('$FAKE_STATE'))['proposals']))")"
: > "$FAKE_LOG"
run_script reseed-federation-demo.sh; RC=$?
AFTER="$(python3 -c "import json;print(json.dumps(json.load(open('$FAKE_STATE'))['domains'])+json.dumps(json.load(open('$FAKE_STATE'))['proposals']))")"
assert_true "repeat reseed exits 0" [ "$RC" -eq 0 ]
assert_true "repeat reseed creates no domain or proposal" [ "$BEFORE" = "$AFTER" ]
assert_true "repeat reseed sends no domain or proposal POST" \
  [ "$(count_requests '^POST /v1/gov/(domains|proposals) ')" = "0" ]

echo
echo "--- Reseed: a same-named legacy domain with another id does not block creation ---"
reset_state
seed_state "st['domains'].append({'id':'bw-legacy-copy','name':'BrightWorks Cooperative Governance','quorum_percent':51,'approval_percent':60,'members':[],'created_at':0})"
run_script reseed-federation-demo.sh; RC=$?
assert_true "domain matched by id, not display name: cooperative domain still created" \
  [ "$(state_query "any(d['id']=='brightworks-cooperative' for d in st['domains'])")" = "True" ]
assert_true "unrelated same-named domain left unchanged" \
  [ "$(state_query "[d['quorum_percent'] for d in st['domains'] if d['id']=='bw-legacy-copy'][0]")" = "51" ]

echo
echo "--- Reseed: an unreadable domain list creates nothing ---"
reset_state
set_fault list_fail '{"path":"/v1/gov/domains","page":1,"status":500}'
run_script reseed-federation-demo.sh; RC=$?
assert_true "reseed exits non-zero when a list cannot be read" [ "$RC" -ne 0 ]
assert_true "no domain POST when the domain list is unreadable" \
  [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]
assert_true "no proposal POST when the domain list is unreadable" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "0" ]

echo
echo "--- Reseed: an unreadable proposal list creates no proposal ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
set_fault list_fail '{"path":"/v1/gov/proposals","page":1,"status":403}'
: > "$FAKE_LOG"
run_script reseed-federation-demo.sh >/dev/null 2>&1; RC=$?
assert_true "no proposal POST when the proposal list is forbidden" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "0" ]
assert_true "reseed reports the failure (non-zero)" [ "$RC" -ne 0 ]

echo
echo "--- Reseed: terminal and near-title proposals are history, not matches ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
# Mark the pre-seed Accepted (history) and add a near-title draft in the same domain
# and an exact-title draft in the legacy domain. Neither may satisfy the lookup.
seed_state "
for p in st['proposals']:
    if p['domain_id']=='brightworks-cooperative':
        p['state']={'Accepted':{'closed_at':1}}
st['proposals'].append({'id':'p-near','domain_id':'brightworks-cooperative','title':'Q1 2026 patronage distribution (draft copy)','description':'','state':'Draft','created_at':900})
st['proposals'].append({'id':'p-legacy','domain_id':'brightworks-governance','title':'Q1 2026 patronage distribution — 3,840 credits across 524 labor hours','description':'','state':'Draft','created_at':901})
"
: > "$FAKE_LOG"
run_script reseed-federation-demo.sh >/dev/null 2>&1; RC=$?
assert_true "a new open pre-seed is created when only history matches" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "1" ]
assert_true "legacy-domain draft and near-title draft are untouched" \
  [ "$(state_query "len([p for p in st['proposals'] if p['id'] in ('p-near','p-legacy') and p['state']=='Draft'])")" = "2" ]
assert_true "history proposal is still Accepted" \
  [ "$(state_query "[p['state'] for p in st['proposals'] if p['domain_id']=='brightworks-cooperative' and isinstance(p['state'],dict)][0]")" = "{'Accepted': {'closed_at': 1}}" ]

echo
echo "--- Reseed: transport failure or 404 or empty body on the domain list creates nothing ---"
reset_state
set_fault transport '["/v1/gov/domains"]'
run_script reseed-federation-demo.sh >/dev/null 2>&1; RC=$?
assert_true "reseed exits non-zero on a transport failure of the domain list" [ "$RC" -ne 0 ]
assert_true "no domain POST after a transport failure" [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]
reset_state
set_fault list_fail '{"path":"/v1/gov/domains","page":1,"status":404}'
run_script reseed-federation-demo.sh >/dev/null 2>&1; RC=$?
assert_true "no domain POST after a 404 on the domain list" [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]
reset_state
set_fault list_fail '{"path":"/v1/gov/domains","page":1,"status":200,"empty_body":true}'
run_script reseed-federation-demo.sh >/dev/null 2>&1; RC=$?
assert_true "an empty 200 body on a list is not read as an empty list" [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]

echo
echo "--- Flow 1 on a cluster with no domain: creates it with its own rules (51/60) ---"
reset_state
run_script flow-1-governance.sh >/dev/null 2>&1; RC=$?
assert_true "flow-1 creates the domain on an empty cluster" \
  [ "$(state_query "any(d['id']=='harbor-homes-cooperative' and d['quorum_percent']==51 and d['approval_percent']==60 for d in st['domains'])")" = "True" ]
assert_text "flow-1 reports the rules it applied on create" "quorum_percent=51 approval_percent=60" "$WORK/out.txt"
assert_true "flow-1 creation path exits 0" [ "$RC" -eq 0 ]

echo
echo "--- Flow 1: a failed create that is not in the list stops the run ---"
reset_state
set_fault domain_post '500'
: > "$FAKE_LOG"
run_script flow-1-governance.sh >/dev/null 2>&1; RC=$?
assert_true "flow-1 exits non-zero when the domain cannot be confirmed" [ "$RC" -ne 0 ]
assert_true "flow-1 sends no proposal after a failed domain create" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "0" ]

# ---------------------------------------------------------------------------
echo
echo "--- Flow 1: reuses the cooperative domain, reports its rules, proof outcomes ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
: > "$FAKE_LOG"
run_script flow-1-governance.sh; RC=$?
assert_true "flow-1 exits 0 on a seeded cluster" [ "$RC" -eq 0 ]
assert_text "flow-1 reports the existing domain was reused" "already exists — reusing it unchanged" "$WORK/out.txt"
assert_text "flow-1 reports the rules in effect for the reused domain (51/60)" "quorum_percent=51 approval_percent=60" "$WORK/out.txt"
assert_true "flow-1 did not create a domain" [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]
assert_text "flow-1 proof step reports RETURNED_AND_MATCHED for a matching accepted proof" "Proof check for this run: RETURNED_AND_MATCHED" "$WORK/out.txt"

echo
echo "--- Flow 1: repeat run reuses the domain and creates a new proposal ---"
: > "$FAKE_LOG"
run_script flow-1-governance.sh; RC=$?
assert_true "repeat flow-1 exits 0" [ "$RC" -eq 0 ]
assert_true "repeat flow-1 creates one more proposal in the same domain" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "1" ]
assert_true "repeat flow-1 did not create a domain" [ "$(count_requests '^POST /v1/gov/domains ')" = "0" ]

echo
echo "--- Flow 1: proof outcomes are reported, never turned into a success claim ---"
for mode in 404 401 403 empty malformed mismatch; do
  reset_state
  run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
  set_fault proof "\"$mode\""
  run_script flow-1-governance.sh >/dev/null 2>&1; RC=$?
  case "$mode" in
    404) label="HIDDEN_OR_MISSING" ;;
    401) label="UNAUTHENTICATED" ;;
    403) label="FORBIDDEN" ;;
    empty) label="EMPTY" ;;
    malformed) label="MALFORMED" ;;
    mismatch) label="MISMATCH" ;;
  esac
  assert_text "flow-1 proof mode $mode reported as $label" "Proof check for this run: $label" "$WORK/out.txt"
  assert_no_text "flow-1 proof mode $mode makes no signing-key claim" "signing key|Signing key" "$WORK/out.txt"
  assert_no_text "flow-1 proof mode $mode shows no verified-proof summary line" "✓ Proof returned" "$WORK/out.txt"
done

# ---------------------------------------------------------------------------
echo
echo "--- Flow 2: finds the pre-seed by domain and exact title, no unfiltered receipt read ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
: > "$FAKE_LOG"
run_script flow-2-patronage.sh >/dev/null 2>&1; RC=$?
assert_text "flow-2 found the exact pre-seed in the cooperative domain" "Found Q1 patronage proposal" "$WORK/out.txt"
assert_true "flow-2 created no fallback proposal" [ "$(count_requests '^POST /v1/gov/proposals ')" = "0" ]
assert_no_text "flow-2 made no unfiltered receipt read" "UNFILTERED_RECEIPT_READ|/v1/receipts/allocations" "$FAKE_LOG"

echo
echo "--- Flow 2: a chain read is made only with a verified decision hash ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
: > "$FAKE_LOG"
run_script flow-2-patronage.sh >/dev/null 2>&1
assert_no_text "flow-2 never resets unrelated cooperatives" "PUT /v1/members|POST /v1/federation/init|POST /v1/coops " "$FAKE_LOG"
assert_text "flow-2 recognizes a bound empty response" "No allocation receipts are recorded" "$WORK/out.txt"
assert_true "flow-2 reads the chain once, by a 64-hex decision hash" \
  [ "$(count_requests '^GET /v1/receipts/chain\?decision_hash=[0-9a-f]{64} ')" = "1" ]
assert_no_text "flow-2 never reads receipts without a hash" "receipts/chain\?decision_hash=( |$)" "$FAKE_LOG"

reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
set_fault proof '"404"'
: > "$FAKE_LOG"
run_script flow-2-patronage.sh >/dev/null 2>&1
assert_true "flow-2 with a 404 proof sends no chain read" \
  [ "$(count_requests '^GET /v1/receipts/chain')" = "0" ]
assert_text "flow-2 with a 404 proof says receipts were not queried" "Not queried: no verified decision_hash" "$WORK/out.txt"

echo "--- Flow 2: an unreadable proposal list stops the run before any create ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
set_fault list_fail '{"path":"/v1/gov/proposals","page":1,"status":401}'
: > "$FAKE_LOG"
run_script flow-2-patronage.sh >/dev/null 2>&1; RC=$?
assert_true "flow-2 exits non-zero on an unreadable list" [ "$RC" -ne 0 ]
assert_true "flow-2 sends no proposal POST on an unreadable list" \
  [ "$(count_requests '^POST /v1/gov/proposals ')" = "0" ]

# ---------------------------------------------------------------------------
echo
echo "--- Flow 4: finds accepted decisions by domain and title, classifies receipts ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
run_script flow-1-governance.sh >/dev/null 2>&1 || true
run_script flow-2-patronage.sh >/dev/null 2>&1 || true
: > "$FAKE_LOG"
set_fault chain '"records"'
run_script flow-4-reporting.sh >/dev/null 2>&1; RC=$?
assert_text "flow-4 counts both kinds of records" "allocations=1 intents=1" "$WORK/out.txt"
assert_text "flow-4 finds the accepted Harbor decision" "Found accepted Harbor Homes decision" "$WORK/out.txt"
assert_text "flow-4 finds the accepted BrightWorks decision" "Found accepted BrightWorks patronage decision" "$WORK/out.txt"
assert_no_text "flow-4 made no unfiltered receipt read" "UNFILTERED_RECEIPT_READ|/v1/receipts/allocations" "$FAKE_LOG"
echo
echo "--- Authorization boundary: a cross-cooperative write is refused (403) ---"
assert_text "Finger Lakes write refusal is counted as evidence only for 401 or 403" "Authorization boundary: write refused" "$WORK/out.txt"
assert_true "Finger Lakes write was sent with its own token to the Harbor cooperative domain" \
  [ "$(count_requests '^POST /v1/gov/proposals coop=fingerlakes-cdn status=403')" -ge 1 ]

echo
echo "--- Flow 4: receipt chain outcomes are reported distinctly ---"
for mode in empty transport 401 403 404 mismatch; do
  reset_state
  run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
  run_script flow-1-governance.sh >/dev/null 2>&1 || true
  case "$mode" in
    transport) set_fault transport '["/v1/receipts/chain"]' ;;
    *) set_fault chain "\"$mode\"" ;;
  esac
  run_script flow-4-reporting.sh >/dev/null 2>&1
  case "$mode" in
    empty) label="200 with no records" ;;
    transport) label="request failed (no HTTP status)" ;;
    401) label="401: the token was not accepted" ;;
    403) label="403: the token lacks the required scope" ;;
    404) label="404: not visible to this token" ;;
    mismatch) label="names a different decision" ;;
  esac
  pattern="Receipt chain: .*$(printf '%s' "$label" | sed 's/[][()*.^$|?+{}\\/]/\\&/g')"
  assert_text "flow-4 chain mode $mode reported as: $label" "$pattern" "$WORK/out.txt"
  assert_no_text "flow-4 chain mode $mode claims no linked evidence" "Harbor Homes: decision linked to receipts" "$WORK/out.txt"
done

echo
echo "--- Flow 4: a non-2xx boundary answer is not counted as evidence ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
run_script flow-1-governance.sh >/dev/null 2>&1 || true
run_script flow-2-patronage.sh >/dev/null 2>&1 || true
set_fault transport '["/v1/gov/proposals"]'
run_script flow-4-reporting.sh >/dev/null 2>&1
assert_text "transport failure on the write attempt is not a refusal" "no authorization verdict" "$WORK/out.txt"
assert_no_text "transport failure on the write is not counted as a boundary" "Authorization boundary: write refused" "$WORK/out.txt"

echo
echo "--- Flow 4: an accepted-looking proof is not claimed when proof is 404 ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
run_script flow-1-governance.sh >/dev/null 2>&1 || true
run_script flow-2-patronage.sh >/dev/null 2>&1 || true
set_fault proof '"404"'
run_script flow-4-reporting.sh >/dev/null 2>&1
assert_text "flow-4 reports the proof as 404 (not diagnosed)" "404: not visible to this token" "$WORK/out.txt"
assert_no_text "flow-4 makes no cryptographic-proof claim without a verified proof" "cryptographic governance proof on record" "$WORK/out.txt"
assert_no_text "flow-4 makes no signing-key claim" "signing key|Signing key" "$WORK/out.txt"

# ---------------------------------------------------------------------------
echo
echo "--- Harness-wide checks ---"
reset_state
run_script reseed-federation-demo.sh >/dev/null 2>&1 || true
run_script flow-1-governance.sh >/dev/null 2>&1 || true
run_script flow-2-patronage.sh >/dev/null 2>&1 || true
run_script flow-4-reporting.sh >/dev/null 2>&1 || true
assert_no_text "no request left the four demo gateway ports" "UNKNOWN_HOST" "$FAKE_LOG"
assert_no_text "no kubectl call outside the expected set" "UNHANDLED_KUBECTL" "$FAKE_LOG"
assert_no_text "no unfiltered receipt read across all flows" "UNFILTERED_RECEIPT_READ" "$FAKE_LOG"

echo
# The economic API returns camelCase. The governance proof uses snake_case.
source "$SCRIPT_DIR/lib-governance-receipts.sh"
hash=$(printf 'ab%.0s' {1..32})
other=$(printf 'cd%.0s' {1..32})
check_chain() {
  printf '%s' "$3" > "$WORK/chain.json"
  assert_true "$1" [ "$(gov_classify 200 "$WORK/chain.json" chain "$hash")" = "$2" ]
}
check_chain "empty body is not an empty chain" MALFORMED ''
check_chain "missing envelope hash" MISMATCH '{"allocations":[],"intents":[]}'
check_chain "snake_case alone is insufficient" MISMATCH '{"decision_hash":"'$hash'","allocations":[],"intents":[]}'
check_chain "unrelated allocation" MISMATCH '{"decisionHash":"'$hash'","allocations":[{"decisionHash":"'$other'"}],"intents":[]}'
check_chain "unrelated intent" MISMATCH '{"decisionHash":"'$hash'","allocations":[],"intents":[{"decisionHash":"'$other'"}]}'
check_chain "missing row hash" MISMATCH '{"decisionHash":"'$hash'","allocations":[{}],"intents":[]}'
check_chain "missing intents" MALFORMED '{"decisionHash":"'$hash'","allocations":[]}'
printf '{"receipt":{"domain_id":"d","proposal_id":"p","outcome":"accepted","decision_hash":"invalid"},"attestations":[{"decision_hash":"invalid"}]}' > "$WORK/bad.json"
if gov_proof_matches "$WORK/bad.json" p d; then
  fail "matching malformed hashes counted as proof"
else
  pass "matching malformed hashes are rejected"
fi

echo "=== Results: ${PASS} passed, ${FAIL} failed ==="
[ "$FAIL" -eq 0 ]
