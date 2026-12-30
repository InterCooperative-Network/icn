#!/usr/bin/env bash
# =============================================================================
# Flow 4 (Optional): Federation Oversight and Institutional Reporting
# Narrative: Finger Lakes CDN — audit view across member coops
#
# What this demonstrates:
#   - Read-only visibility across autonomous member coops
#   - Governance and expenditure evidence for grant/compliance reporting
#   - Federation-level reporting without centralized control
#   - Audit without bureaucracy: query records, don't own them
#   - Claims in this report follow the outcomes this run observed (see Step 11)
#
# Core institutional question:
#   "Can this produce trustworthy reporting without adding massive admin overhead?"
#
# The scenario:
#   Finger Lakes CDN needs to submit a quarterly report to a regional funder.
#   The funder wants evidence that member coops are governing themselves
#   accountably: real votes, real treasury decisions, real provenance.
#   Amara Diallo (Executive Director) needs this without calling each coop
#   and asking them to send spreadsheets.
#
# Known cluster constraints (as of 2026-03-18):
#   - treasury:read/write scopes are in ALLOWED_SCOPES and DEMO_DEFAULT_SCOPES — resolved
#   - Some receipt/execution endpoints may require elevated scopes (signing key gap)
#   - Flow 4 gracefully handles unavailable endpoints with presenter narration
#
# Usage:    ./demo/scripts/flow-4-reporting.sh
# Duration: ~5 minutes live (or use as self-serve walkthrough)
# Audience: Funders, grant reviewers, cooperative developers, ecosystem orgs
# Requires: kubectl access to K3s cluster, icnctl inside all 4 pods
# Prereq:   Flows 1-3 should have been run (or reseed-federation-demo.sh)
# =============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "$SCRIPT_DIR/lib-demo-ports.sh"
source "$SCRIPT_DIR/lib-governance-receipts.sh"

# Parse presenter mode flag
for _arg in "$@"; do
  case "$_arg" in
    --present)  export PRESENTER_MODE="present"  ;;
    --narrated) export PRESENTER_MODE="narrated" ;;
  esac
done
unset _arg

# ---------------------------------------------------------------------------
# Node DIDs (fixed at pod init)
# ---------------------------------------------------------------------------
HARBOR_NODE_DID="did:icn:zyWqWVqGERfRvUz4LVGd4coCZDuNhnufxRpNVTR1BBA7"
BRIGHTWORKS_NODE_DID="did:icn:zHdQuwTTniwcV4TT1ZcfXsVP7dCojE5czv7vUghmNSmgB"
RIVERCITY_NODE_DID="did:icn:zDMiXkUafnaRfeA8tdPCYiKwMRFsPJ9uN4LeFwWR7cZs3"
FINGERLAKES_NODE_DID="did:icn:zE5E8bz7XrJGr6WozTbUNfSN3he3sUqYaCo4jifFKi4Ln"

# ---------------------------------------------------------------------------
# Temp file for response bodies
# ---------------------------------------------------------------------------
_RESP_FILE="$(mktemp)"
trap 'rm -f "$_RESP_FILE"' EXIT

# ---------------------------------------------------------------------------
# _do_curl <url> <method> [body] [token]
# WHY this exists and MAINTENANCE NOTE: see flow-1-governance.sh.
# ---------------------------------------------------------------------------
_do_curl() {
  local url="$1" method="${2:-GET}" body="${3:-}" token="${4:-}"
  local _tmp
  _tmp=$(mktemp)

  local args=(-s -o "$_tmp" -w "%{http_code}" -X "$method" -H "Accept: application/json")
  [ -n "$token" ] && args+=(-H "Authorization: Bearer $token")
  if [ -n "$body" ]; then
    args+=(-H "Content-Type: application/json" -d "$body")
  fi

  # curl prints its own code (000 on a connection failure); never append another.
  DEMO_LAST_HTTP_CODE=$(curl "${args[@]}" "$url" 2>/dev/null) || DEMO_LAST_HTTP_CODE="000"
  [[ "$DEMO_LAST_HTTP_CODE" =~ ^[1-5][0-9][0-9]$ ]] || DEMO_LAST_HTTP_CODE="000"
  export DEMO_LAST_HTTP_CODE
  cp "$_tmp" "$_RESP_FILE"
  rm -f "$_tmp"
}

_pretty() {
  python3 -m json.tool 2>/dev/null < "$_RESP_FILE" || cat "$_RESP_FILE"
  echo ""
}

_field() {
  python3 -c "
import sys, json
with open('$_RESP_FILE') as f:
    d = json.load(f)
v = d.get('$1', '')
if isinstance(v, dict) and len(v) == 1:
    print(list(v.keys())[0])
elif isinstance(v, dict):
    print(json.dumps(v))
else:
    print(v)
" 2>/dev/null || echo ""
}

# _show_or_narrate <label> <fallback_description>
# Shows the API response if 2xx; narrates the fallback if not.
_show_or_narrate() {
  local label="$1"
  local fallback="$2"
  if [[ "$DEMO_LAST_HTTP_CODE" =~ ^2 ]]; then
    result "${label} (HTTP ${DEMO_LAST_HTTP_CODE}):"
    _pretty
  else
    aside "${label}: HTTP ${DEMO_LAST_HTTP_CODE} — ${fallback}"
    echo ""
  fi
}

# ---------------------------------------------------------------------------
# Audit report counters
# ---------------------------------------------------------------------------
_EVIDENCE_ITEMS=0
_GAPS=0
_evidence() { (( _EVIDENCE_ITEMS += 1 )); result "  ✓ $1"; }
_gap()      { (( _GAPS       += 1 )); aside "  · $1 (deployment scope gap)"; }

# ---------------------------------------------------------------------------
# STEP 0: Setup
# ---------------------------------------------------------------------------
narrate "Step 0: Connecting to all four coop nodes"
_beat ""
aside "Finger Lakes CDN reads across Harbor Homes, BrightWorks, River City, and its own node"

demo_ports_up
demo_wait_ready 30
result "All 4 gateways are up"
echo ""

narrate "Authenticating all participants"
_beat ""
_TF=$(mktemp)
demo_get_token delta > "$_TF";       FINGERLAKES_TOKEN="$(cat "$_TF")"
demo_get_token gamma > "$_TF";       HARBOR_TOKEN="$(cat "$_TF")"
demo_get_token alpha > "$_TF";       BRIGHTWORKS_TOKEN="$(cat "$_TF")"
demo_get_token beta  > "$_TF";       RIVERCITY_TOKEN="$(cat "$_TF")"
rm -f "$_TF"

[ -z "$FINGERLAKES_TOKEN" ] && { fail "Could not get Finger Lakes token"; exit 1; }
[ -z "$HARBOR_TOKEN" ]      && { fail "Could not get Harbor Homes token"; exit 1; }
[ -z "$BRIGHTWORKS_TOKEN" ] && { fail "Could not get BrightWorks token";  exit 1; }
[ -z "$RIVERCITY_TOKEN" ]   && { fail "Could not get River City token";   exit 1; }

result "Finger Lakes CDN          — authenticated"
result "Harbor Homes Cooperative  — authenticated"
result "BrightWorks Cooperative   — authenticated"
result "River City Tool Library   — authenticated"
echo ""

# ---------------------------------------------------------------------------
# STEP 1: The reporting scenario
# ---------------------------------------------------------------------------
narrate "Step 1: The reporting scenario"
_beat "Amara is a program officer at a foundation that funds cooperatives. She needs to verify that Harbor Homes and BrightWorks actually did what they said they did — governed democratically, distributed surplus fairly."
echo "  Finger Lakes CDN has submitted a grant application to a regional"
echo "  foundation that funds cooperative ecosystem development."
echo ""
echo "  The foundation's due-diligence request:"
echo "    'Please provide evidence that member cooperatives are governing"
echo "     themselves accountably: real votes, real decisions, real provenance.'"
echo ""
echo "  Amara Diallo (Executive Director) needs to produce this report"
echo "  without calling each coop and asking them to email spreadsheets."
echo ""
echo "  The ICN approach: query governance records directly."
echo "  No spreadsheets. No email chains. No manual aggregation."
echo ""
aside "This is the funder question: accountability at scale without bureaucracy"
echo ""

# _outcome_text <class>
# Plain wording for a lookup outcome from lib-governance-receipts.sh. A 404 is
# not explained further: the gateway does not say why it is returned.
_outcome_text() {
  case "$1" in
    OK)                echo "receipts returned with records" ;;
    RETURNED_AND_MATCHED)   echo "proof returned and names this decision" ;;
    NO_DECISION_HASH)  echo "proof returned without a usable decision hash" ;;
    MISMATCH)          echo "response names a different decision (not used)" ;;
    HIDDEN_OR_MISSING) echo "404: not visible to this token, or no such record" ;;
    UNAUTHENTICATED)   echo "401: the token was not accepted" ;;
    FORBIDDEN)         echo "403: the token lacks the required scope" ;;
    TRANSPORT)         echo "request failed (no HTTP status)" ;;
    EMPTY)             echo "200 with no records" ;;
    MALFORMED)         echo "200 with an unexpected body" ;;
    NOT_QUERIED)       echo "not queried" ;;
    *)                 echo "unexpected response ($1)" ;;
  esac
}

# ---------------------------------------------------------------------------
# STEP 2: Harbor Homes — roof repair governance evidence
# ---------------------------------------------------------------------------
narrate "Step 2: Harbor Homes — governance and capital expenditure evidence"
_beat "The proof lookup below reports whether this run could read a proof for the decision and whether it names that decision."
echo "  Looking up the Harbor Homes decision by domain '${HARBOR_COOP_ID}' and its exact title..."
echo ""

HARBOR_DECISION_HASH=""
HARBOR_PROOF_OUTCOME="NOT_QUERIED"
HARBOR_CHAIN_OUTCOME="NOT_QUERIED"
HARBOR_PROPOSAL_ID=""
FLOW1_TITLE="Authorize \$12,000 Capital Reserve Draw — Building A Roof Repair"

_HLIST="$(mktemp)"
if gov_list_all "$HARBOR_URL" "$HARBOR_TOKEN" "/v1/gov/proposals" "$_HLIST"; then
  HARBOR_PROPOSAL_ID="$(gov_find_proposal "$_HLIST" "$HARBOR_COOP_ID" "$FLOW1_TITLE" accepted || true)"
else
  warn "Harbor Homes proposal list unreadable (${GOV_LAST_CLASS})"
fi
rm -f "$_HLIST"

if [ -z "$HARBOR_PROPOSAL_ID" ]; then
  aside "No accepted Harbor Homes decision with this title in this domain."
  aside "Run flow-1-governance.sh first to create and vote the roof repair decision."
else
  result "Found accepted Harbor Homes decision: ${HARBOR_PROPOSAL_ID}"
  _evidence "Harbor Homes: accepted governance decision on record"
  _do_curl "${HARBOR_URL}/v1/gov/proposals/${HARBOR_PROPOSAL_ID}" GET "" "$HARBOR_TOKEN"
  if [[ "$DEMO_LAST_HTTP_CODE" =~ ^2 ]]; then
    echo "  Full governance record:"
    _pretty
  fi

  _PF="$(mktemp)"
  _pcode="$(gov_fetch "${HARBOR_URL}/v1/gov/proposals/${HARBOR_PROPOSAL_ID}/proof" "$HARBOR_TOKEN" "$_PF")"
  HARBOR_PROOF_OUTCOME="$(gov_classify "$_pcode" "$_PF" proof)"
  if [ "$HARBOR_PROOF_OUTCOME" = "OK" ]; then
    if gov_proof_matches "$_PF" "$HARBOR_PROPOSAL_ID" "$HARBOR_COOP_ID"; then
      HARBOR_DECISION_HASH="$(gov_decision_hash_hex "$_PF")"
      if [ -n "$HARBOR_DECISION_HASH" ]; then
        HARBOR_PROOF_OUTCOME="RETURNED_AND_MATCHED"
        _evidence "Harbor Homes: governance proof returned for this decision and domain"
      else
        HARBOR_PROOF_OUTCOME="NO_DECISION_HASH"
      fi
    else
      HARBOR_PROOF_OUTCOME="MISMATCH"
    fi
  fi
  rm -f "$_PF"
  aside "Harbor Homes proof check: $(_outcome_text "$HARBOR_PROOF_OUTCOME")"
fi
echo ""

# ---------------------------------------------------------------------------
# STEP 3: BrightWorks — patronage distribution evidence
# ---------------------------------------------------------------------------
narrate "Step 3: BrightWorks — patronage distribution evidence"
_beat "The patronage lookup below reports which records this run could read. Anything not read is reported as not verified."
echo "  Looking up the BrightWorks Q1 decision by domain '${BRIGHTWORKS_COOP_ID}' and its exact title..."
echo ""

BW_PATRONAGE_ID=""
Q1_TITLE="Q1 2026 patronage distribution — 3,840 credits across 524 labor hours"
_BLIST="$(mktemp)"
if gov_list_all "$BRIGHTWORKS_URL" "$BRIGHTWORKS_TOKEN" "/v1/gov/proposals" "$_BLIST"; then
  BW_PATRONAGE_ID="$(gov_find_proposal "$_BLIST" "$BRIGHTWORKS_COOP_ID" "$Q1_TITLE" accepted || true)"
else
  warn "BrightWorks proposal list unreadable (${GOV_LAST_CLASS})"
fi
rm -f "$_BLIST"

if [ -n "$BW_PATRONAGE_ID" ]; then
  result "Found accepted BrightWorks patronage decision: ${BW_PATRONAGE_ID}"
  _do_curl "${BRIGHTWORKS_URL}/v1/gov/proposals/${BW_PATRONAGE_ID}" GET "" "$BRIGHTWORKS_TOKEN"
  if [[ "$DEMO_LAST_HTTP_CODE" =~ ^2 ]]; then
    echo "  BrightWorks Q1 patronage proposal (state: Accepted):"
    _pretty
    _evidence "BrightWorks: Q1 patronage ratified by member vote (${BW_PATRONAGE_ID})"
  else
    aside "BrightWorks decision record: HTTP ${DEMO_LAST_HTTP_CODE} — not counted as evidence"
  fi
else
  aside "No accepted BrightWorks Q1 patronage decision in this domain."
  aside "Run flow-2-patronage.sh first. Nothing is claimed for this step."
fi
echo ""

# ---------------------------------------------------------------------------
# STEP 4: Ledger history — BrightWorks
# ---------------------------------------------------------------------------
narrate "Step 4: BrightWorks — ledger history and allocation trail"
_beat "Every transaction, in order. The foundation can trace the surplus from Q1 close → formula → vote → settlement → member balances."
echo ""

_do_curl "${BRIGHTWORKS_URL}/v1/ledger/${BRIGHTWORKS_COOP_ID}/history" GET "" "$BRIGHTWORKS_TOKEN"
if [[ "$DEMO_LAST_HTTP_CODE" =~ ^2 ]]; then
  result "BrightWorks ledger history (HTTP ${DEMO_LAST_HTTP_CODE}):"
  _pretty
  _evidence "BrightWorks: ledger history queryable with decision provenance"
elif [ "$DEMO_LAST_HTTP_CODE" = "403" ] || [ "$DEMO_LAST_HTTP_CODE" = "401" ]; then
  _gap "BrightWorks: ledger history (ledger:read scope constraint)"
  echo "  What ledger history shows a funder:"
  echo "    - Each patronage entry with the governance decision that authorized it"
  echo "    - Member DIDs as recipients (pseudonymous unless mapped to names)"
  echo "    - Amounts, timestamps, and formula context from the proposal memo"
  echo "    - Not checked in this run: re-deriving each entry from public inputs"
  echo ""
else
  aside "Ledger history: HTTP ${DEMO_LAST_HTTP_CODE}"
fi
echo ""

# ---------------------------------------------------------------------------
# STEP 5: Receipt chain — economic provenance
# ---------------------------------------------------------------------------
narrate "Step 5: Receipt chain — allocation provenance across the federation"
_beat ""
echo ""

if [ -z "$HARBOR_DECISION_HASH" ]; then
  aside "Receipt chain not queried: no verified decision hash for the Harbor Homes decision."
  aside "Proof check: $(_outcome_text "$HARBOR_PROOF_OUTCOME")"
  aside "The chain is read only by decision hash. An unscoped read is not made."
else
  aside "Querying Harbor Homes receipt chain for decision: ${HARBOR_DECISION_HASH:0:16}..."
  _CF="$(mktemp)"
  _ccode="$(gov_fetch "${HARBOR_URL}/v1/receipts/chain?decision_hash=${HARBOR_DECISION_HASH}" "$HARBOR_TOKEN" "$_CF")"
  HARBOR_CHAIN_OUTCOME="$(gov_classify "$_ccode" "$_CF" chain)"
  _binding="$(gov_chain_binding "$_CF" "$HARBOR_DECISION_HASH")"
  if [ "$_binding" = "mismatch" ] || { [ "$_binding" = "absent" ] && [ "$HARBOR_CHAIN_OUTCOME" = "OK" ]; }; then
    HARBOR_CHAIN_OUTCOME="MISMATCH"
  fi
  if [ "$HARBOR_CHAIN_OUTCOME" = "OK" ]; then
    result "Receipt chain for this decision: $(gov_chain_summary "$_CF")"
    _evidence "Harbor Homes: decision linked to receipts in its chain"
  else
    aside "Receipt chain: $(_outcome_text "$HARBOR_CHAIN_OUTCOME")"
  fi
  rm -f "$_CF"
fi
echo ""

# ---------------------------------------------------------------------------
# STEP 6: River City — federation agreement evidence
# ---------------------------------------------------------------------------
narrate "Step 6: River City Tool Library — federation coordination evidence"
_beat "The federation agreement is also auditable. River City didn't just claim they were cooperating with BrightWorks — the agreement is on the record."
echo ""

# Exact lookup: the River City domain, the flow-3 title (only the numeric run
# tag varies), and state Accepted. Substring matches are never used.
RC_DOMAIN_ID="rivercity-governance"
RC_TITLE_PREFIX="Authorize equipment-sharing: metalworking access ↔ BrightWorks maintenance ("
_RC_LIST="$(mktemp)"
RC_EQUIP_ID=""
if gov_list_all "$RIVERCITY_URL" "$RIVERCITY_TOKEN" "/v1/gov/proposals" "$_RC_LIST"; then
  RC_EQUIP_ID="$(python3 - "$_RC_LIST" "$RC_DOMAIN_ID" "$RC_TITLE_PREFIX" <<'PY' || true
import json, re, sys
path, dom, prefix = sys.argv[1:4]
with open(path, encoding="utf-8") as fh:
    doc = json.load(fh)
pat = re.compile("^" + re.escape(prefix) + r"\d{1,6}\)$")
def state(p):
    s = p.get("state")
    if isinstance(s, dict) and len(s) == 1:
        return next(iter(s))
    return s if isinstance(s, str) else ""
def created(p):
    v = p.get("created_at")
    return (1, float(v), "") if isinstance(v, (int, float)) else (0, 0.0, str(v or ""))
hits = [p for p in doc.get("data", [])
        if p.get("domain_id") == dom and isinstance(p.get("title"), str)
        and pat.match(p["title"]) and state(p) == "Accepted"]
if hits:
    print(max(hits, key=lambda p: (created(p), str(p.get("id", "")))).get("id", ""))
PY
)"
  rm -f "$_RC_LIST"
  if [ -n "$RC_EQUIP_ID" ]; then
    result "Found River City equipment-sharing record in state Accepted: ${RC_EQUIP_ID}"
    _evidence "River City: equipment-sharing record is in state Accepted (read this run)"
  else
    aside "No accepted River City equipment-sharing record for this flow was found."
    aside "Not counted as evidence. Run flow-3-federation.sh and let it close first."
  fi
else
  rm -f "$_RC_LIST"
  aside "River City governance list could not be read (${GOV_LAST_CLASS}); not counted as evidence"
fi
echo ""

# ---------------------------------------------------------------------------
# STEP 7: Finger Lakes CDN — federation view across all coops
# ---------------------------------------------------------------------------
narrate "Step 7: Finger Lakes CDN — federation overview"
_beat ""
echo "  This is Finger Lakes CDN's value to the funder: a cross-coop view"
echo "  that no single cooperative can produce for itself."
echo ""

_do_curl "${FINGERLAKES_URL}/v1/federation/coops" GET "" "$FINGERLAKES_TOKEN"
_show_or_narrate "Federation members visible to Finger Lakes CDN" \
  "federation:read scope; federation schema is implemented"

# Federation status
_do_curl "${FINGERLAKES_URL}/v1/federation/status" GET "" "$FINGERLAKES_TOKEN"
_show_or_narrate "Federation status" "status endpoint may need initialization"

# Clearing agreements (if any from Flow 3)
_do_curl "${FINGERLAKES_URL}/v1/federation/clearing" GET "" "$FINGERLAKES_TOKEN"
_show_or_narrate "Active clearing agreements" \
  "clearing:read scope; run flow-3-federation.sh to create an agreement"
echo ""

# ---------------------------------------------------------------------------
# STEP 8: Authorization boundary — read without write
# This is the concrete proof of "visibility without control."
# We use the Finger Lakes CDN token (authenticated against delta/Finger Lakes)
# to attempt a WRITE on Harbor Homes' governance, then a READ.
# Read should succeed (governance data is queryable by federation participants).
# Write should be rejected (Harbor Homes has not granted Finger Lakes CDN control).
# ---------------------------------------------------------------------------
narrate "Step 8: The authorization boundary — read without write"
_beat "This is a security boundary. Amara can read everything she needs to verify. She cannot create transactions, cast votes, or modify anything. Read access only."
echo "  This is what 'visibility without control' means in practice."
echo "  Using Finger Lakes CDN's token, we attempt two operations on Harbor Homes:"
echo "    1. Write: try to create a governance proposal on Harbor Homes' node"
echo "    2. Read:  query Harbor Homes' governance proposals"
echo ""
echo "  The write should be rejected. The read should succeed."
echo "  That boundary — visible, demonstrated, not merely claimed — is the"
echo "  institutional trust property that makes ICN useful to intermediary orgs."
echo ""

# Attempt 1: Write. Only 401 or 403 counts as a refusal. A 404, a transport
# failure or any other status is reported as what it is, not as a boundary.
aside "Attempting write: POST /v1/gov/proposals on Harbor Homes (Finger Lakes token)"
_do_curl "${HARBOR_URL}/v1/gov/proposals" POST \
  "{\"domain_id\":\"${HARBOR_COOP_ID}\",\"title\":\"Finger Lakes CDN: test write attempt\",\"description\":\"This should be rejected — Finger Lakes CDN does not have write access to Harbor Homes governance.\",\"payload\":{\"type\":\"text\",\"body\":\"test\"}}" \
  "$FINGERLAKES_TOKEN"

WRITE_OUTCOME="$DEMO_LAST_HTTP_CODE"
case "$DEMO_LAST_HTTP_CODE" in
  401|403)
    result "Write refused (HTTP ${DEMO_LAST_HTTP_CODE}) — Finger Lakes CDN cannot create proposals on Harbor Homes"
    _evidence "Authorization boundary: write refused (HTTP ${DEMO_LAST_HTTP_CODE}) for a federation token"
    ;;
  2[0-9][0-9])
    warn "Write was accepted (HTTP ${DEMO_LAST_HTTP_CODE}) — boundary not enforced in this run"
    aside "Presenter: report this as a finding, not as a passed boundary check."
    ;;
  *)
    aside "Write attempt: HTTP ${DEMO_LAST_HTTP_CODE} — no authorization verdict; not counted as evidence"
    ;;
esac
echo ""

# Attempt 2: Read
aside "Attempting read: GET /v1/gov/proposals on Harbor Homes (Finger Lakes token)"
_do_curl "${HARBOR_URL}/v1/gov/proposals" GET "" "$FINGERLAKES_TOKEN"
READ_OUTCOME="$DEMO_LAST_HTTP_CODE"
case "$DEMO_LAST_HTTP_CODE" in
  2[0-9][0-9])
    result "Read succeeded (HTTP ${DEMO_LAST_HTTP_CODE}) — Harbor Homes proposals visible to federation participant"
    _evidence "Authorization boundary: read permitted for Finger Lakes CDN's token"
    ;;
  401|403)
    aside "Read refused (HTTP ${DEMO_LAST_HTTP_CODE}): this token cannot read Harbor Homes proposals"
    _gap "Cross-coop read with federation token refused (HTTP ${DEMO_LAST_HTTP_CODE})"
    ;;
  *)
    aside "Read attempt: HTTP ${DEMO_LAST_HTTP_CODE} — no verdict; not counted as evidence"
    ;;
esac
echo ""

# ---------------------------------------------------------------------------
# STEP 9: Governance dashboard (if available)
# ---------------------------------------------------------------------------
narrate "Step 9: Governance dashboard — cooperative health at a glance"
_beat "One view across multiple coops. Active proposals, recent decisions, ledger activity. This is what a network of cooperatives looks like from the outside."
echo ""

# Try the governance dashboard endpoint (if a charter_id exists)
# This is experimental — the endpoint exists but requires a charter ID
aside "Governance dashboard requires a charter ID (cooperative constitution)"
aside "Charter-based governance is part of the CCL (Cooperative Contract Language) layer"
echo ""
echo "  What the governance dashboard would show:"
echo "    - Active proposals across all domains"
echo "    - Vote participation rates"
echo "    - Decision latency (average time from proposal to decision)"
echo "    - Treasury authorization utilization"
echo "    - Member engagement metrics"
echo ""
aside "This view is designed for a cooperative board, not just funders"
echo ""

# ---------------------------------------------------------------------------
# STEP 9: The grant report summary
# ---------------------------------------------------------------------------
narrate "Step 10: The grant report — what Amara has to show the foundation"
_beat "The lines below state what this run observed. A step whose data was not returned is reported as not verified."
echo ""
echo "  Finger Lakes CDN's quarterly report to the regional funder:"
echo ""
echo "  Finger Lakes CDN's quarterly report, from what this run observed:"
echo ""
echo "  Harbor Homes Cooperative"
echo "    Decision record:  $( [ -n "$HARBOR_PROPOSAL_ID" ] && echo "accepted, ${HARBOR_PROPOSAL_ID}" || echo "not found this run")"
echo "    Proof check:      $(_outcome_text "$HARBOR_PROOF_OUTCOME")"
echo "    Receipt chain:    $(_outcome_text "$HARBOR_CHAIN_OUTCOME")"
echo "  BrightWorks Cooperative"
echo "    Decision record:  $( [ -n "$BW_PATRONAGE_ID" ] && echo "accepted, ${BW_PATRONAGE_ID}" || echo "not found this run")"
echo "  Verification: query each member node's /v1/gov/proposals with its own token."
echo ""
aside "The foundation can verify any claim in this report independently"
aside "by querying the same endpoints — no intermediary required"
echo ""

# ---------------------------------------------------------------------------
# STEP 10: What is deployed vs. what remains
# ---------------------------------------------------------------------------
narrate "Step 11: What this run verified, and what it did not"
_beat "Claims here follow the outcomes above. A step that did not return verifiable data is reported as not verified."
echo ""
echo "  Harbor Homes decision:  $( [ -n "$HARBOR_PROPOSAL_ID" ] && echo "found (${HARBOR_PROPOSAL_ID})" || echo "not found")"
echo "  Proof check:            $(_outcome_text "$HARBOR_PROOF_OUTCOME")"
echo "  Receipt chain:          $(_outcome_text "$HARBOR_CHAIN_OUTCOME")"
echo "  Authorization write:    HTTP ${WRITE_OUTCOME:-not run}"
echo "  Authorization read:     HTTP ${READ_OUTCOME:-not run}"
echo ""
echo "  Presenter note: state only what the lines above show. A 404 is not a"
echo "  diagnosis, and no deployment configuration is inferred from it."
echo ""

# ---------------------------------------------------------------------------
# Final summary
# ---------------------------------------------------------------------------
echo "================================================================"
echo " FLOW 4 COMPLETE"
echo " Federation oversight and institutional reporting demonstrated."
echo ""
echo " Evidence collected in this session:"
result "  Items collected: ${_EVIDENCE_ITEMS}"
aside  "  Scope gaps:      ${_GAPS} (deployment constraints, not design gaps)"
echo ""
echo " What this run queried:"
echo "   - Governance and receipt reads for Harbor Homes, BrightWorks and River City"
echo "   - Each read is reported with its HTTP outcome; see the lines above"
echo "   - A read that was refused or not returned is not counted as evidence"
echo ""
echo " Outcomes for this run:"
echo "   Harbor Homes proof:    $(_outcome_text "$HARBOR_PROOF_OUTCOME")"
echo "   Harbor Homes receipts: $(_outcome_text "$HARBOR_CHAIN_OUTCOME")"
echo "   Authorization write:   HTTP ${WRITE_OUTCOME:-not run}"
echo "   Authorization read:    HTTP ${READ_OUTCOME:-not run}"
echo ""
echo " Presenter note (audience: funders):"
echo "   'This is what accountability without bureaucracy looks like. Each line"
echo "    above reports only what the cooperatives returned. Anything else is"
echo "    reported as not verified.'"
echo "================================================================"
