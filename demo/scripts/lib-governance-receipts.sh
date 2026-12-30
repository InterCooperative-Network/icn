#!/usr/bin/env bash
# demo/scripts/lib-governance-receipts.sh
#
# Shared helpers for the governance and receipt demo flows and the reseed script.
# Source this file. It defines functions only and makes no network call at load.
#
# Lookup rules
#   - A proposal is matched by exact governance domain id AND exact title.
#     Substring matches are never used: they cross cooperatives and records.
#   - A receipt read is authorised by the caller's token cooperative id. The
#     gateway only returns receipts whose domain_id equals that cooperative id,
#     so demo domains are named after their cooperative id.
#
# Outcome classes returned by gov_classify
#   OK                 2xx with the expected JSON shape and content
#   EMPTY              2xx, but no records (or an empty body on a non-list shape)
#   UNAUTHENTICATED    401: no bearer token, or the token is not accepted
#   FORBIDDEN          403: the token is accepted but lacks the scope or coop
#   HIDDEN_OR_MISSING  404: the gateway does not distinguish hidden from missing
#   TRANSPORT          curl failed or produced no HTTP status (000)
#   MALFORMED          2xx whose body is not the expected JSON shape
#   UNEXPECTED         any other HTTP status
#
# Body shapes accepted by gov_classify
#   list   {"data": [...]}                 EMPTY when the list is empty; an empty body is MALFORMED
#   record object with an "id" field       OK when present
#   proof  object with a "receipt" object  OK when present
#   chain  {"allocations": [...], "intents": [...]}  EMPTY when both are empty
#   any    any non-empty JSON              EMPTY when null, {} or []

# gov_fetch URL TOKEN OUTFILE [METHOD] [BODY]
# Prints the HTTP status code and always returns 0. A transport failure prints
# "000". The response body is written to OUTFILE.
gov_fetch() {
  local url="$1" token="${2:-}" out="$3" method="${4:-GET}" body="${5:-}"
  local -a args=(-s -o "$out" -w '%{http_code}' -X "$method" -H 'Accept: application/json')
  if [ -n "$token" ]; then
    args+=(-H "Authorization: Bearer $token")
  fi
  if [ -n "$body" ]; then
    args+=(-H 'Content-Type: application/json' -d "$body")
  fi
  local code rc=0
  code=$(curl "${args[@]}" "$url" 2>/dev/null) || rc=$?
  if [ "$rc" -ne 0 ] || [[ ! "$code" =~ ^[1-5][0-9][0-9]$ ]]; then
    printf '000'
    return 0
  fi
  printf '%s' "$code"
  return 0
}

# gov_classify CODE FILE [SHAPE]
# Prints one outcome class (see the table above).
gov_classify() {
  local code="$1" file="$2" shape="${3:-any}"
  case "$code" in
    000) echo TRANSPORT; return 0 ;;
    401) echo UNAUTHENTICATED; return 0 ;;
    403) echo FORBIDDEN; return 0 ;;
    404) echo HIDDEN_OR_MISSING; return 0 ;;
  esac
  if [[ ! "$code" =~ ^2[0-9][0-9]$ ]]; then
    echo UNEXPECTED
    return 0
  fi
  python3 - "$file" "$shape" <<'PY'
import json, sys

path, shape = sys.argv[1], sys.argv[2]
try:
    with open(path, encoding="utf-8", errors="replace") as fh:
        raw = fh.read()
except OSError:
    print("MALFORMED")
    sys.exit(0)
if not raw.strip():
    # A list endpoint always answers with JSON. An empty body is not an empty
    # list, so it must not be read as "no records" (that would allow a create).
    print("MALFORMED" if shape == "list" else "EMPTY")
    sys.exit(0)
try:
    doc = json.loads(raw)
except ValueError:
    print("MALFORMED")
    sys.exit(0)

if shape == "list":
    if not isinstance(doc, dict) or not isinstance(doc.get("data"), list):
        print("MALFORMED")
    else:
        print("EMPTY" if not doc["data"] else "OK")
elif shape == "record":
    if not isinstance(doc, dict) or "id" not in doc:
        print("MALFORMED")
    else:
        print("OK")
elif shape == "proof":
    if not isinstance(doc, dict) or not isinstance(doc.get("receipt"), dict):
        print("MALFORMED")
    else:
        print("OK")
elif shape == "chain":
    if (not isinstance(doc, dict)
            or not isinstance(doc.get("allocations"), list)
            or not isinstance(doc.get("intents"), list)):
        print("MALFORMED")
    else:
        print("EMPTY" if not doc["allocations"] and not doc["intents"] else "OK")
else:
    print("EMPTY" if doc in (None, {}, []) else "OK")
PY
}

# gov_list_all BASE TOKEN PATH OUTFILE
# Reads every page of a list endpoint (limit=100, following the cursor) and
# writes the merged result to OUTFILE as {"data": [...]}.
# Returns 0 on OK or EMPTY. Otherwise returns 1 and sets GOV_LAST_CLASS to the
# class of the failing page. OUTFILE is left absent on failure.
gov_list_all() {
  local base="$1" token="$2" path="$3" out="$4"
  local page acc cursor="" url code class more i
  page="$(mktemp)"
  acc="$(mktemp)"
  printf '{"data": []}' > "$acc"
  GOV_LAST_CLASS=""
  for i in $(seq 1 100); do
    url="${base}${path}?limit=100"
    if [ -n "$cursor" ]; then
      url="${url}&cursor=$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$cursor")"
    fi
    code="$(gov_fetch "$url" "$token" "$page")"
    class="$(gov_classify "$code" "$page" list)"
    if [ "$class" != "OK" ] && [ "$class" != "EMPTY" ]; then
      GOV_LAST_CLASS="$class"
      rm -f "$page" "$acc"
      return 1
    fi
    more="$(python3 - "$page" "$acc" <<'PY'
import json, sys
page_path, acc_path = sys.argv[1], sys.argv[2]
with open(page_path, encoding="utf-8") as fh:
    page = json.load(fh)
with open(acc_path, encoding="utf-8") as fh:
    acc = json.load(fh)
acc["data"].extend(page.get("data", []))
with open(acc_path, "w", encoding="utf-8") as fh:
    json.dump(acc, fh)
pag = page.get("pagination") or {}
if pag.get("has_more"):
    print("more\t" + str(pag.get("cursor") or ""))
else:
    print("done\t")
PY
)" || { GOV_LAST_CLASS="MALFORMED"; rm -f "$page" "$acc"; return 1; }
    case "$more" in
      done*)
        cp "$acc" "$out"
        rm -f "$page" "$acc"
        return 0
        ;;
      more*)
        cursor="${more#*$'\t'}"
        if [ -z "$cursor" ]; then
          GOV_LAST_CLASS="MALFORMED"
          rm -f "$page" "$acc"
          return 1
        fi
        ;;
    esac
  done
  GOV_LAST_CLASS="MALFORMED"
  rm -f "$page" "$acc"
  return 1
}

# gov_domain_has_id LISTFILE DOMAIN_ID
# Exit 0 when a domain whose id equals DOMAIN_ID exactly is in the list.
gov_domain_has_id() {
  python3 - "$1" "$2" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    doc = json.load(fh)
wanted = sys.argv[2]
sys.exit(0 if any(d.get("id") == wanted for d in doc.get("data", [])) else 1)
PY
}

# gov_domain_rules LISTFILE DOMAIN_ID
# Prints "quorum_percent=<n> approval_percent=<n>" for the domain. The read
# shape nests the rules under config.params as quorum_percentage and
# approval_threshold_percentage (GovernanceParams). The create request uses the
# shorter quorum_percent and approval_percent names; this helper reads only the
# params names. Prints "not-reported" when the API omits them.
gov_domain_rules() {
  python3 - "$1" "$2" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    doc = json.load(fh)
found = {}
READ_KEYS = {"quorum_percentage": "quorum_percent",
             "approval_threshold_percentage": "approval_percent"}
def walk(node):
    if isinstance(node, dict):
        for key, value in node.items():
            if key in READ_KEYS and key not in found \
                    and isinstance(value, (int, float)):
                found[READ_KEYS[key]] = value
            walk(value)
    elif isinstance(node, list):
        for value in node:
            walk(value)
for domain in doc.get("data", []):
    if domain.get("id") == sys.argv[2]:
        walk(domain)
        break
if "quorum_percent" in found and "approval_percent" in found:
    print("quorum_percent=%s approval_percent=%s" % (found["quorum_percent"], found["approval_percent"]))
else:
    print("not-reported")
PY
}

# gov_find_proposal LISTFILE DOMAIN_ID TITLE [open-ended|accepted]
# Prints the id of the proposal whose domain_id and title both match exactly.
# "open-ended" considers only proposals that are not yet terminal; "accepted"
# considers only proposals whose state is Accepted.
# When several match, the newest (created_at, then id) is chosen, so repeat
# runs resolve deterministically. Exit 1 and no output when nothing matches.
gov_find_proposal() {
  python3 - "$1" "$2" "$3" "${4:-}" <<'PY'
import json, sys
path, domain_id, title, mode = sys.argv[1:5]
with open(path, encoding="utf-8") as fh:
    doc = json.load(fh)
OPEN_ENDED = {"Draft", "Deliberation", "Open"}

def state_label(state):
    if isinstance(state, dict) and len(state) == 1:
        return next(iter(state))
    return state if isinstance(state, str) else ""

def created_key(p):
    value = p.get("created_at")
    if isinstance(value, (int, float)):
        return (1, float(value), "")
    return (0, 0.0, str(value or ""))

matches = []
for p in doc.get("data", []):
    if p.get("domain_id") != domain_id or p.get("title") != title:
        continue
    if mode == "open-ended" and state_label(p.get("state")) not in OPEN_ENDED:
        continue
    if mode == "accepted" and state_label(p.get("state")) != "Accepted":
        continue
    matches.append(p)
if not matches:
    sys.exit(1)
best = max(matches, key=lambda p: (created_key(p), str(p.get("id", ""))))
print(best.get("id", ""))
PY
}

# gov_state_label LISTFILE PROPOSAL_ID
# Prints the proposal state name ("Draft", "Accepted", ...) or nothing.
gov_state_label() {
  python3 - "$1" "$2" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    doc = json.load(fh)
for p in doc.get("data", []):
    if p.get("id") == sys.argv[2]:
        state = p.get("state")
        if isinstance(state, dict) and len(state) == 1:
            print(next(iter(state)))
        elif isinstance(state, str):
            print(state)
        break
PY
}

# gov_decision_hash_hex PROOFFILE
# Prints the decision hash as lowercase hex, taken from a proof response that
# carries receipt.decision_hash as a 32-byte array or a 64-character hex string.
# Prints nothing when the hash is absent or malformed.
gov_decision_hash_hex() {
  python3 - "$1" <<'PY'
import binascii, json, sys
try:
    with open(sys.argv[1], encoding="utf-8") as fh:
        doc = json.load(fh)
except (OSError, ValueError):
    sys.exit(0)
dh = (doc.get("receipt") or {}).get("decision_hash")
if isinstance(dh, list) and len(dh) == 32 and all(isinstance(b, int) and 0 <= b <= 255 for b in dh):
    print(binascii.hexlify(bytes(dh)).decode())
elif isinstance(dh, str) and len(dh) == 64 and all(c in "0123456789abcdefABCDEF" for c in dh):
    print(dh.lower())
PY
}

# gov_proof_matches PROOFFILE PROPOSAL_ID DOMAIN_ID
# Exit 0 only when all of these hold:
#   - the receipt names this proposal and this domain;
#   - the receipt outcome is "accepted" (these flows prove accepted decisions);
#   - at least one attestation carries the receipt's decision_hash.
# Signatures are NOT verified locally. This checks that the returned record is
# internally consistent and refers to the decision asked for. It is not a
# cryptographic verification.
gov_proof_matches() {
  python3 - "$1" "$2" "$3" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    doc = json.load(fh)
receipt = doc.get("receipt") or {}
if receipt.get("proposal_id") != sys.argv[2] or receipt.get("domain_id") != sys.argv[3]:
    sys.exit(1)
if receipt.get("outcome") != "accepted":
    sys.exit(1)
def norm(v):
    if isinstance(v, list):
        return bytes(v).hex() if all(isinstance(b, int) and 0 <= b <= 255 for b in v) else None
    if isinstance(v, str):
        return v.lower()
    return None
want = norm(receipt.get("decision_hash"))
if not want:
    sys.exit(1)
atts = doc.get("attestations") or []
ok = any(isinstance(a, dict) and norm(a.get("decision_hash")) == want for a in atts)
sys.exit(0 if ok else 1)
PY
}

# gov_chain_summary CHAINFILE
# Prints "allocations=<n> intents=<n>" for a chain response.
gov_chain_summary() {
  python3 - "$1" <<'PY'
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    doc = json.load(fh)
print("allocations=%d intents=%d" % (len(doc.get("allocations", [])), len(doc.get("intents", []))))
PY
}

# gov_chain_binding CHAINFILE HEX
# Prints how the chain response is tied to the decision that was asked for:
#   match   it echoes the same decision hash
#   mismatch it echoes a different decision hash
#   absent  there is no decision_hash field (or no body)
# Checked before the record counts, so an empty chain that names another
# decision is never reported as an empty chain for this one.
gov_chain_binding() {
  python3 - "$1" "$2" <<'PY'
import json, sys
try:
    with open(sys.argv[1], encoding="utf-8") as fh:
        raw = fh.read()
except OSError:
    raw = ""
try:
    doc = json.loads(raw) if raw.strip() else None
except ValueError:
    doc = None
if not isinstance(doc, dict) or "decision_hash" not in doc:
    print("absent")
elif str(doc.get("decision_hash", "")).lower() == sys.argv[2].lower():
    print("match")
else:
    print("mismatch")
PY
}
