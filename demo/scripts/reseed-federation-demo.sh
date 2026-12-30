#!/usr/bin/env bash
# demo/scripts/reseed-federation-demo.sh
# Reset all four federation demo nodes to canonical state.
#
# Usage: ./demo/scripts/reseed-federation-demo.sh
# Idempotent: safe to run multiple times.
#
# What this does:
#   1. Starts kubectl port-forwards for all 4 coop gateways
#   2. Fetches auth tokens from each pod via icnctl
#   3. Creates the coop record on each node (if missing)
#   4. Ensures the governance domains on each node, matched by exact id
#      (cooperative domains use the cooperative id; legacy domains are kept)
#   5. Creates the Q1 patronage pre-seed on BrightWorks when no open proposal
#      with that exact title exists in the BrightWorks domain (Flow 2)
#   6. Updates the node's self-DID display name on each gateway
#   7. Prints a summary of what was seeded vs. what already existed
#
# Nothing is closed, reopened or deleted. Existing proposals, including
# terminal ones, are historical records and are left as they are. If a
# gateway list cannot be read in full, the script creates nothing for that
# check and counts it as a failure.
#
# NOTE: ICN gateway state is in-memory and does not survive pod restarts.
# If pods have been restarted since last reseed, all prior state is gone
# and this script recreates it from scratch (fully idempotent either way).
#
# NOTE: Each pod has a fixed DID assigned at init time. The DIDs are:
#   alpha (BrightWorks):  did:icn:zHdQuwTTniwcV4TT1ZcfXsVP7dCojE5czv7vUghmNSmgB
#   beta  (River City):   did:icn:zDMiXkUafnaRfeA8tdPCYiKwMRFsPJ9uN4LeFwWR7cZs3
#   gamma (Harbor Homes): did:icn:zyWqWVqGERfRvUz4LVGd4coCZDuNhnufxRpNVTR1BBA7
#   delta (Finger Lakes): did:icn:zE5E8bz7XrJGr6WozTbUNfSN3he3sUqYaCo4jifFKi4Ln
# These are NOT configurable — they are fixed in the k8s keystore secrets.
#
# NOTE: The governance domain GET-by-ID endpoint (/v1/gov/domains/{id}) has a
# known routing inconsistency: domains appear in the list response but 404 on
# direct GET. Idempotency is implemented by checking the list response, not
# the direct GET.
#
# NOTE: No API exists to set proposal status to "approved" directly. The Q1
# patronage proposal is seeded as Draft. Flow 2 demonstrates the approval
# workflow live. If a pre-approved patronage proposal is needed, it must be
# opened for voting and then voted through (open + vote + close).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
source "${SCRIPT_DIR}/lib-demo-ports.sh"
source "${SCRIPT_DIR}/lib-governance-receipts.sh"

# ---------------------------------------------------------------------------
# Internal counters for the summary
# ---------------------------------------------------------------------------
_SEEDED=0
_SKIPPED=0
_FAILED=0

_count_seeded()  { (( _SEEDED  += 1 )); }
_count_skipped() { (( _SKIPPED += 1 )); }
_count_failed()  { (( _FAILED  += 1 )); }

# ---------------------------------------------------------------------------
# Port-forward management
# We start port-forwards manually here (not via demo_ports_up) because
# demo_ports_up registers an EXIT trap that fires on subshell exit, which
# causes races when run non-interactively. We clean up at the end ourselves.
# ---------------------------------------------------------------------------
_PF_PIDS=()

_start_port_forwards() {
  aside "Starting port-forwards for all 4 gateways..."
  kubectl port-forward -n icn-coop-alpha svc/icn-alpha 18081:8080 \
    >/tmp/pf-18081.log 2>&1 &
  _PF_PIDS+=($!)
  kubectl port-forward -n icn-coop-beta svc/icn-beta 18082:8080 \
    >/tmp/pf-18082.log 2>&1 &
  _PF_PIDS+=($!)
  kubectl port-forward -n icn-coop-gamma svc/icn-gamma 18083:8080 \
    >/tmp/pf-18083.log 2>&1 &
  _PF_PIDS+=($!)
  kubectl port-forward -n icn-coop-delta svc/icn-delta 18084:8080 \
    >/tmp/pf-18084.log 2>&1 &
  _PF_PIDS+=($!)
  sleep 2
  aside "Port-forward PIDs: ${_PF_PIDS[*]}"
}

_stop_port_forwards() {
  for pid in "${_PF_PIDS[@]:-}"; do
    kill "$pid" 2>/dev/null || true
  done
  for pid in "${_PF_PIDS[@]:-}"; do
    wait "$pid" 2>/dev/null || true
  done
  _PF_PIDS=()
}

_wait_all_ready() {
  local max_wait="${1:-30}"
  local deadline=$(( $(date +%s) + max_wait ))
  local -a urls=("$BRIGHTWORKS_URL" "$RIVERCITY_URL" "$HARBOR_URL" "$FINGERLAKES_URL")
  local -a names=("BrightWorks" "River City" "Harbor Homes" "Finger Lakes")
  local -a ready=(0 0 0 0)

  aside "Waiting up to ${max_wait}s for all 4 gateways..."
  while [ "$(date +%s)" -lt "$deadline" ]; do
    local all=1
    for i in 0 1 2 3; do
      [ "${ready[$i]}" = "1" ] && continue
      local code
      code=$(curl -s -o /dev/null -w "%{http_code}" --connect-timeout 2 \
        "${urls[$i]}/v1/health" 2>/dev/null || echo "000")
      if [ "$code" = "200" ]; then
        ready[$i]=1
        result "${names[$i]} gateway ready"
      fi
    done
    for i in 0 1 2 3; do [ "${ready[$i]}" != "1" ] && all=0; done
    [ "$all" = "1" ] && return 0
    sleep 1
  done
  for i in 0 1 2 3; do
    [ "${ready[$i]}" != "1" ] && fail "${names[$i]} gateway did not become ready"
  done
  return 1
}

# ---------------------------------------------------------------------------
# Token fetching (delegates to demo_get_token from lib-demo-ports.sh)
# ---------------------------------------------------------------------------
_get_token() {
  local coop="$1"
  demo_get_token "$coop"
}

# ---------------------------------------------------------------------------
# Helpers
# ---------------------------------------------------------------------------

# _ensure_federation_init <url> <coop_id> <name> <token>
# Initializes the federation module if not already initialized.
# Requires federation:admin scope in token.
_ensure_federation_init() {
  local url="$1" coop_id="$2" name="$3" token="$4"
  local status
  status=$(curl -s -w "\n%{http_code}" -o /dev/null \
    -H "Authorization: Bearer $token" \
    "${url}/v1/federation/status" 2>/dev/null | tail -1 || echo "000")
  if [ "$status" = "200" ]; then
    local initialized
    initialized=$(curl -s -H "Authorization: Bearer $token" \
      "${url}/v1/federation/status" 2>/dev/null | \
      python3 -c "import sys,json; d=json.load(sys.stdin); print(d.get('initialized','false'))" 2>/dev/null || echo "false")
    if [ "$initialized" = "True" ] || [ "$initialized" = "true" ]; then
      aside "  Federation already initialized on ${coop_id} — skipping"
      _count_skipped
      return 0
    fi
  fi
  local resp code
  resp=$(curl -s -w "\n%{http_code}" \
    -X POST "${url}/v1/federation/init" \
    -H "Authorization: Bearer $token" \
    -H "Content-Type: application/json" \
    -d "{\"coop_id\":\"${coop_id}\",\"name\":\"${name}\"}" 2>/dev/null)
  code=$(echo "$resp" | tail -1)
  if [[ "$code" =~ ^2 ]]; then
    result "  Federation initialized: ${coop_id} (HTTP ${code})"
    _count_seeded
  else
    warn "  Federation init: HTTP ${code} — ${coop_id}"
  fi
}

# _coop_exists <url> <coop_id> <token> → 0 if exists, 1 if not
_coop_exists() {
  local url="$1" coop_id="$2" token="$3"
  local code
  code=$(curl -s -o /dev/null -w "%{http_code}" \
    -H "Authorization: Bearer $token" \
    "${url}/v1/coops/${coop_id}" 2>/dev/null || echo "000")
  [ "$code" = "200" ]
}

# _ensure_coop <url> <coop_id> <name> <token>
_ensure_coop() {
  local url="$1" coop_id="$2" name="$3" token="$4"
  if _coop_exists "$url" "$coop_id" "$token"; then
    aside "  Coop '${coop_id}': already exists"
    _count_skipped
    return 0
  fi
  local code
  code=$(curl -s -o /tmp/reseed-coop.json -w "%{http_code}" -X POST \
    -H "Authorization: Bearer $token" \
    -H "Content-Type: application/json" \
    -d "{\"id\":\"${coop_id}\",\"name\":\"${name}\"}" \
    "${url}/v1/coops" 2>/dev/null || echo "000")
  if [[ "$code" =~ ^2 ]]; then
    result "  Coop '${coop_id}': created (${code})"
    _count_seeded
  else
    warn "  Coop '${coop_id}': create failed (HTTP ${code}) — $(cat /tmp/reseed-coop.json 2>/dev/null | python3 -c 'import sys,json; d=json.load(sys.stdin); print(d.get("error","?"))' 2>/dev/null || echo '?')"
    _count_failed
  fi
}

# ---------------------------------------------------------------------------
# Governance domains and proposals
#
# Identity rules:
#   - A governance domain is identified by its exact id. Existence is checked
#     against the id field of a complete, paginated list. Display names are
#     never used for matching: two domains can share a name.
#   - A proposal is identified by domain id plus exact title. Substring
#     matches are not used, and nothing outside the target domain is read
#     for matching or changed.
#   - Existing domains and proposals are never edited, closed or deleted.
#   - If the list cannot be read completely, nothing is created: an incomplete
#     list would look like "missing" and create a duplicate.
# ---------------------------------------------------------------------------

# Governance domain ids. A cooperative's domain id equals its cooperative id,
# because the receipt read path only returns receipts whose domain_id equals
# the caller's cooperative id. Legacy ids stay in place, unchanged.
BRIGHTWORKS_GOV_DOMAIN_ID="$BRIGHTWORKS_COOP_ID"
HARBOR_GOV_DOMAIN_ID="$HARBOR_COOP_ID"
BRIGHTWORKS_LEGACY_DOMAIN_ID="brightworks-governance"
HARBOR_LEGACY_DOMAIN_ID="harborhomes-governance"

# _ensure_domain <url> <domain_id> <name> <node_did> <token> <quorum> <approval>
_ensure_domain() {
  local url="$1" domain_id="$2" name="$3" node_did="$4" token="$5"
  local quorum="$6" approval="$7"
  local list code body
  list="$(mktemp)"
  if ! gov_list_all "$url" "$token" "/v1/gov/domains" "$list"; then
    warn "  Domain '${domain_id}': domain list unreadable (${GOV_LAST_CLASS}) — not creating"
    _count_failed
    rm -f "$list"
    return 1
  fi
  if gov_domain_has_id "$list" "$domain_id"; then
    aside "  Domain '${domain_id}': already exists (id match) — left unchanged"
    _count_skipped
    rm -f "$list"
    return 0
  fi
  rm -f "$list"

  body=$(python3 -c "
import json, sys
print(json.dumps({
    'id': sys.argv[1],
    'name': sys.argv[2],
    'profile': 'cooperative_default',
    'quorum_percent': int(sys.argv[3]),
    'approval_percent': int(sys.argv[4]),
    'voting_period_days': 7,
    'members': [sys.argv[5]],
}))" "$domain_id" "$name" "$quorum" "$approval" "$node_did")
  local resp; resp="$(mktemp)"
  code=$(gov_fetch "${url}/v1/gov/domains" "$token" "$resp" POST "$body")
  rm -f "$resp"
  if [[ "$code" =~ ^2 ]]; then
    result "  Domain '${domain_id}': created (${code}, quorum ${quorum}% / approval ${approval}%)"
    _count_seeded
    return 0
  fi

  # A non-2xx create is not trusted on its own (the error text is not a
  # contract). Re-read the list: the domain counts as present only if its id
  # now appears in a complete list.
  list="$(mktemp)"
  if gov_list_all "$url" "$token" "/v1/gov/domains" "$list" && gov_domain_has_id "$list" "$domain_id"; then
    aside "  Domain '${domain_id}': present after create returned HTTP ${code} — left unchanged"
    _count_skipped
    rm -f "$list"
    return 0
  fi
  rm -f "$list"
  warn "  Domain '${domain_id}': create failed (HTTP ${code}) and id not found in list"
  _count_failed
  return 1
}

# _ensure_proposal <url> <domain_id> <title> <description> <payload_json> <token>
# Creates the canonical proposal only when no non-terminal proposal has this
# exact domain id and exact title. A terminal proposal (accepted, rejected,
# cancelled, ...) is history: it is never reopened, and it does not block a
# fresh pre-seed for the next flow run.
_ensure_proposal() {
  local url="$1" domain_id="$2" title="$3" description="$4" payload="$5" token="$6"
  local title_short="${title:0:40}"
  local list existing body code prop_id
  list="$(mktemp)"
  if ! gov_list_all "$url" "$token" "/v1/gov/proposals" "$list"; then
    warn "  Proposal '${title_short}...': proposal list unreadable (${GOV_LAST_CLASS}) — not creating"
    _count_failed
    rm -f "$list"
    return 1
  fi
  existing="$(gov_find_proposal "$list" "$domain_id" "$title" open-ended || true)"
  rm -f "$list"
  if [ -n "$existing" ]; then
    aside "  Proposal '${title_short}...': open pre-seed already exists as ${existing} — skipping"
    _count_skipped
    return 0
  fi

  body=$(python3 -c "
import json, sys
print(json.dumps({
    'domain_id': sys.argv[1],
    'title': sys.argv[2],
    'description': sys.argv[3],
    'payload': json.loads(sys.argv[4]),
}))" "$domain_id" "$title" "$description" "$payload")
  local resp; resp="$(mktemp)"
  code=$(gov_fetch "${url}/v1/gov/proposals" "$token" "$resp" POST "$body")
  prop_id=$(python3 -c "import sys,json
try:
    print(json.load(open(sys.argv[1])).get('id',''))
except Exception:
    pass" "$resp" 2>/dev/null || true)
  rm -f "$resp"
  if [[ "$code" =~ ^2 ]] && [ -n "$prop_id" ]; then
    result "  Proposal '${title_short}...': created as ${prop_id} (${code})"
    _count_seeded
  else
    warn "  Proposal '${title_short}...': create failed (HTTP ${code})"
    _count_failed
  fi
}

# _list_proposals <url> <token> → diagnostic print of the node's proposals (read-only)
_list_proposals() {
  local url="$1" token="$2"
  curl -s \
    -H "Authorization: Bearer $token" \
    "${url}/v1/gov/proposals" 2>/dev/null \
    | python3 -c "
import sys, json
try:
    d = json.load(sys.stdin)
    for p in d.get('data', []):
        print(p['id'], '|', p.get('title','?'), '|', p.get('state','?'))
except:
    pass
" 2>/dev/null || true
}

# _update_display_name <url> <coop_id> <node_did> <display_name> <token>
# NOTE: PUT /v1/members/{coop_id}/{did}/profile is self-service only —
# the JWT subject must match the DID being edited. This updates the node
# identity's display name, not individual human members.
_update_display_name() {
  local url="$1" coop_id="$2" node_did="$3" display_name="$4" token="$5"
  local code
  code=$(curl -s -o /tmp/reseed-profile.json -w "%{http_code}" -X PUT \
    -H "Authorization: Bearer $token" \
    -H "Content-Type: application/json" \
    -d "{\"display_name\":\"${display_name}\"}" \
    "${url}/v1/members/${coop_id}/${node_did}/profile" 2>/dev/null || echo "000")
  if [[ "$code" =~ ^2 ]]; then
    result "  Display name set to '${display_name}' (${code})"
    _count_seeded
  else
    warn "  Display name update failed (HTTP ${code}) — $(cat /tmp/reseed-profile.json 2>/dev/null | python3 -c 'import sys,json; d=json.load(sys.stdin); print(d.get("error","?"))' 2>/dev/null || echo '?')"
    _count_failed
  fi
}

# ---------------------------------------------------------------------------
# Per-coop seed functions
# ---------------------------------------------------------------------------

# NOTE: Node DIDs are fixed at pod init time. Confirmed from live cluster
# on 2026-03-07. If pods are rebuilt, these DIDs will change and this
# script must be updated.
ALPHA_DID="did:icn:zHdQuwTTniwcV4TT1ZcfXsVP7dCojE5czv7vUghmNSmgB"
BETA_DID="did:icn:zDMiXkUafnaRfeA8tdPCYiKwMRFsPJ9uN4LeFwWR7cZs3"
GAMMA_DID="did:icn:zyWqWVqGERfRvUz4LVGd4coCZDuNhnufxRpNVTR1BBA7"
DELTA_DID="did:icn:zE5E8bz7XrJGr6WozTbUNfSN3he3sUqYaCo4jifFKi4Ln"

seed_brightworks() {
  narrate "Seeding BrightWorks Cooperative (alpha / port 18081)"
  local token
  token=$(_get_token alpha) || { fail "  Could not get alpha token"; _count_failed; return 1; }

  _ensure_federation_init "$BRIGHTWORKS_URL" "$BRIGHTWORKS_COOP_ID" "BrightWorks Cooperative" "$token"
  _ensure_coop "$BRIGHTWORKS_URL" "$BRIGHTWORKS_COOP_ID" "BrightWorks Cooperative" "$token"
  _update_display_name "$BRIGHTWORKS_URL" "$BRIGHTWORKS_COOP_ID" "$ALPHA_DID" "BrightWorks Cooperative" "$token"
  # Legacy domain: ensured by id, never edited. Kept so existing records resolve.
  _ensure_domain "$BRIGHTWORKS_URL" "$BRIGHTWORKS_LEGACY_DOMAIN_ID" "BrightWorks Governance" "$ALPHA_DID" "$token" 60 67 || true
  _seed_patronage "$token"
}

_seed_patronage() {
  local token="$1"
  # Cooperative governance domain: id equals the cooperative id, so receipts
  # written under it are visible to the cooperative's own token.
  if _ensure_domain "$BRIGHTWORKS_URL" "$BRIGHTWORKS_GOV_DOMAIN_ID" "BrightWorks Cooperative Governance" "$ALPHA_DID" "$token" 60 67; then
    # Flow 2: Q1 patronage proposal (pre-seeded as Draft, voted through live during Flow 2).
    # Matched by exact domain id and exact title; no other proposal is read or changed.
    _ensure_proposal \
      "$BRIGHTWORKS_URL" \
      "$BRIGHTWORKS_GOV_DOMAIN_ID" \
      "Q1 2026 patronage distribution — 3,840 credits across 524 labor hours" \
      "Q1 has closed. Total distributable surplus is 3,840 credits, to be allocated proportionally to member labor hours. Allocation formula: (member_hours / 524) * 3840. Rosa Mendez (Treasurer) has verified the figures." \
      '{"type":"text","body":"Allocations: Yusuf Okafor 880 credits (120h), Devraj Singh 843 credits (115h), Anton Kowalski 763 credits (104h), Camille Tran 719 credits (98h), Rosa Mendez 638 credits (87h). Total: 3843 credits distributed."}' \
      "$token" || true
  else
    aside "  Q1 pre-seed skipped: domain '${BRIGHTWORKS_GOV_DOMAIN_ID}' is not confirmed"
  fi

  # Print current proposal state for diagnostics
  aside "  Current proposals:"
  _list_proposals "$BRIGHTWORKS_URL" "$token" | sed 's/^/    /'
}

seed_rivercity() {
  narrate "Seeding River City Tool Library (beta / port 18082)"
  local token
  token=$(_get_token beta) || { fail "  Could not get beta token"; _count_failed; return 1; }

  _ensure_federation_init "$RIVERCITY_URL" "$RIVERCITY_COOP_ID" "River City Tool Library" "$token"
  _ensure_coop "$RIVERCITY_URL" "$RIVERCITY_COOP_ID" "River City Tool Library" "$token"
  _update_display_name "$RIVERCITY_URL" "$RIVERCITY_COOP_ID" "$BETA_DID" "River City Tool Library" "$token"
  _ensure_domain "$RIVERCITY_URL" "rivercity-governance" "River City Governance" "$BETA_DID" "$token" 60 67 || true

  aside "  Current proposals:"
  _list_proposals "$RIVERCITY_URL" "$token" | sed 's/^/    /'
}

seed_harborhomes() {
  narrate "Seeding Harbor Homes Cooperative (gamma / port 18083)"
  local token
  token=$(_get_token gamma) || { fail "  Could not get gamma token"; _count_failed; return 1; }

  _ensure_federation_init "$HARBOR_URL" "$HARBOR_COOP_ID" "Harbor Homes Cooperative" "$token"
  _ensure_coop "$HARBOR_URL" "$HARBOR_COOP_ID" "Harbor Homes Cooperative" "$token"
  _update_display_name "$HARBOR_URL" "$HARBOR_COOP_ID" "$GAMMA_DID" "Harbor Homes Cooperative" "$token"
  # Legacy domain: ensured by id, never edited.
  _ensure_domain "$HARBOR_URL" "$HARBOR_LEGACY_DOMAIN_ID" "Harbor Homes Governance" "$GAMMA_DID" "$token" 60 67 || true
  # Cooperative governance domain: id equals the cooperative id (see flow-1).
  # Created with the Harbor cooperative rules (51/60), the same rules flow 1
  # creates. An existing domain is never edited; flow 1 reports the rules in effect.
  _ensure_domain "$HARBOR_URL" "$HARBOR_GOV_DOMAIN_ID" "Harbor Homes Cooperative Governance" "$GAMMA_DID" "$token" 51 60 || true

  aside "  Current proposals:"
  _list_proposals "$HARBOR_URL" "$token" | sed 's/^/    /'
}

seed_fingerlakes() {
  narrate "Seeding Finger Lakes CDN (delta / port 18084)"
  local token
  token=$(_get_token delta) || { fail "  Could not get delta token"; _count_failed; return 1; }

  _ensure_federation_init "$FINGERLAKES_URL" "$FINGERLAKES_COOP_ID" "Finger Lakes Cooperative Development Network" "$token"
  _ensure_coop "$FINGERLAKES_URL" "$FINGERLAKES_COOP_ID" "Finger Lakes Cooperative Development Network" "$token"
  _update_display_name "$FINGERLAKES_URL" "$FINGERLAKES_COOP_ID" "$DELTA_DID" "Finger Lakes CDN" "$token"
  _ensure_domain "$FINGERLAKES_URL" "fingerlakes-governance" "Finger Lakes Governance" "$DELTA_DID" "$token" 60 67 || true

  # NOTE: federation history transactions (maintenance contributions, dues)
  # from federation-history.json are narrative context only — there is no
  # POST endpoint to seed ledger history without a live settlement flow.
  # The federation-history.json is consumed by presenter scripts for narration.

  aside "  Current proposals:"
  _list_proposals "$FINGERLAKES_URL" "$token" | sed 's/^/    /'
}

# ---------------------------------------------------------------------------
# seed_fingerlakes_compute
#
# Flow 5 (commons compute) requires a trust edge in the Delta node's in-memory
# TrustGraph. The compute actor calls trust_service.trust_score(submitter_did)
# on admission; MIN_TRUST_SUBMIT = 0.1.
#
# Trust state lives in-memory and resets on pod restart. The HTTP trust API
# (/v1/trust/attest) was added after the current K3s binary was deployed
# (2026-02-28). We use icnctl trust add via gRPC (port 5655 inside pod) as
# the supported path for this binary vintage.
#
# Idempotent: adding the same trust edge multiple times is safe.
#
# NOTE: Port 5655 is the internal gRPC port inside the Delta pod. It is NOT
# the Kubernetes NodePort (30655). Use kubectl exec to reach it.
# ---------------------------------------------------------------------------
_DELTA_GRPC_INTERNAL="[::1]:5655"

seed_fingerlakes_compute() {
  narrate "Seeding Finger Lakes CDN compute trust (Flow 5)"

  aside "  Seeding trust edge: $DELTA_DID → score 0.85 (MIN_TRUST_SUBMIT = 0.1)"
  aside "  via gRPC at $_DELTA_GRPC_INTERNAL inside pod"

  if kubectl exec -n "$FINGERLAKES_NS" deploy/icn-delta -- \
      icnctl --endpoint "$_DELTA_GRPC_INTERNAL" trust add \
      "$DELTA_DID" 0.85 --label "compute-demo" \
      >/dev/null 2>&1; then
    result "  Compute trust seeded: $DELTA_DID score=0.85"
    _count_seeded
  else
    warn "  Compute trust seed failed — Flow 5 may reject task submission"
    warn "  Retry: kubectl exec -n \"$FINGERLAKES_NS\" deploy/icn-delta -- icnctl --endpoint $_DELTA_GRPC_INTERNAL trust add $DELTA_DID 0.85"
    _count_failed
  fi
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------

# Flow 2 has already started the forwards. Leave other cooperatives untouched.
if [ "${1:-}" = "--patronage-only" ]; then
  token=$(_get_token alpha)
  [ -n "$token" ] || exit 1
  _seed_patronage "$token"
  exit "$_FAILED"
fi

echo "=== ICN Federation Demo — Reseed to Canonical State ==="
echo "    $(date)"
echo

_start_port_forwards
_wait_all_ready 30

echo ""
seed_brightworks
seed_rivercity
seed_harborhomes
seed_fingerlakes
seed_fingerlakes_compute

_stop_port_forwards

echo ""
echo "=== Reseed summary ==="
result "  Seeded:  ${_SEEDED}"
aside  "  Skipped: ${_SKIPPED} (already in place)"
if [ "$_FAILED" -gt 0 ]; then
  fail "  Failed:  ${_FAILED} (see warnings above)"
else
  result "  Failed:  0"
fi

echo ""
echo "Canonical state:"
echo "  brightworks-cooperative  — governance domain 'brightworks-cooperative' + open Q1 patronage pre-seed"
echo "  river-city-tool-library  — coop + governance domain 'rivercity-governance'"
echo "  harbor-homes-cooperative — governance domain 'harbor-homes-cooperative' (Flow 1 votes here)"
echo "  fingerlakes-cdn          — coop + governance domain + compute trust seeded (score=0.85)"
echo "  Legacy domains 'brightworks-governance' and 'harborhomes-governance' are kept unchanged."
echo ""
echo "Run flows:"
echo "  Flow 1 (Harbor Homes governance):  bash demo/scripts/flow-1-governance.sh"
echo "  Flow 2 (BrightWorks patronage):    bash demo/scripts/flow-2-patronage.sh"
echo "  Flow 3 (federation agreement):     bash demo/scripts/flow-3-federation.sh"
echo "  Flow 5 (commons compute):          bash demo/scripts/flow-5-compute.sh"
echo ""
if [ "$_FAILED" -gt 0 ]; then
  echo "WARNING: ${_FAILED} operation(s) failed. Demo may be in partial state."
  echo "Re-run this script or check port-forwards manually."
  exit 1
fi
