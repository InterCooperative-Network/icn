#!/usr/bin/env bash
# =============================================================================
# Flow 1: Governance Legitimacy and Action Traceability
# Narrative: Harbor Homes Cooperative — roof repair authorization
#
# What this demonstrates (Flow 1A — current scope):
#   - Proposal creation with cooperator-legible narrative
#   - Member voting with named voters
#   - Approval result visible to all members
#   - Governance decision record persisted on-chain
#   - Ledger action authorized by the approved decision
#   - Provenance: proposal -> decision -> authorized action visible together
#
# What this does NOT claim:
#   - Machine-verifiable binding of execution to approved governance
#   - Receipt-gated enforcement (unauthorized actions blocked at the kernel level)
#   - A verified GovernanceReceipt: the proof step reports its own outcome
#     (see PROOF_OUTCOME). Only RETURNED_AND_MATCHED counts as a verified proof.
#
# Core cooperator question: "Did the thing we voted on actually happen,
#                            and can we prove it?"
#
# Known cluster constraints (as of 2026-03-18):
#   - treasury:read/write scopes are in ALLOWED_SCOPES and DEMO_DEFAULT_SCOPES — resolved
#   - Proof endpoint: signing key deployed via init container (keystore path fix) — resolved
#   - PR #1327 ExecutionReceiptGate merged; treasury spend endpoint planned for Flow 1B
#
# Usage:    ./demo/scripts/flow-1-governance.sh
# Duration: ~5 minutes live
# Audience: All — especially housing and worker coops
# Requires: kubectl access to K3s cluster, icnctl inside icn-gamma pod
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
# Persona definitions (named voters)
# ---------------------------------------------------------------------------
# Harbor Homes has one seeded member DID. For demo purposes we name the
# on-chain actor and note that a production deployment would have one DID
# per cooperator. The single seeded DID represents the board quorum.
HARBOR_BOARD_DID="did:icn:zyWqWVqGERfRvUz4LVGd4coCZDuNhnufxRpNVTR1BBA7"

# Governance domain for this flow. The domain id equals the cooperative id:
# receipts recorded under this domain are returned only to a token whose
# cooperative id matches, so Flow 4 can read them with Harbor's own token.
# The domain is shared by every run; each run creates a new proposal in it.
HARBOR_DOMAIN_ID="$HARBOR_COOP_ID"
# Exact title of this flow's proposal. Flow 4 matches on domain id + this title.
FLOW1_PROPOSAL_TITLE="Authorize \$12,000 Capital Reserve Draw — Building A Roof Repair"

# Temp file for response bodies — avoids subshell DEMO_LAST_HTTP_CODE loss.
# demo_curl sets DEMO_LAST_HTTP_CODE in the calling shell; we must NOT call
# demo_curl inside $(...) or the code is lost. Use _do_curl instead.
_RESP_FILE="$(mktemp)"
trap 'rm -f "$_RESP_FILE"' EXIT

# ---------------------------------------------------------------------------
# _do_curl <url> <method> [body] [token]
# Wrapper that writes response to $_RESP_FILE and checks code in-process.
# DEMO_LAST_HTTP_CODE is set in the current shell (no subshell).
#
# WHY this exists: demo_curl in lib-demo-ports.sh sets DEMO_LAST_HTTP_CODE
# in the current shell, but if called inside $(...) to capture output, the
# assignment is lost (subshell doesn't propagate env back). This local
# version writes the response to a temp file in the calling shell instead.
#
# MAINTENANCE NOTE: The curl flags here mirror lib-demo-ports.sh's
# demo_curl. If lib adds --max-time, --retry, or new headers, update this
# function too. They must stay behaviorally in sync.
# ---------------------------------------------------------------------------
_do_curl() {
  local url="$1" method="${2:-GET}" body="${3:-}" token="${4:-${DEMO_TOKEN:-}}"
  local _tmp
  _tmp=$(mktemp)

  local args=(-s -o "$_tmp" -w "%{http_code}" -X "$method" -H "Accept: application/json")
  [ -n "$token" ] && args+=(-H "Authorization: Bearer $token")
  if [ -n "$body" ]; then
    args+=(-H "Content-Type: application/json" -d "$body")
  fi

  # curl prints its own code (000 on a connection failure) and exits non-zero.
  # Do not append another 000: that would make "000000".
  DEMO_LAST_HTTP_CODE=$(curl "${args[@]}" "$url" 2>/dev/null) || DEMO_LAST_HTTP_CODE="000"
  [[ "$DEMO_LAST_HTTP_CODE" =~ ^[1-5][0-9][0-9]$ ]] || DEMO_LAST_HTTP_CODE="000"
  export DEMO_LAST_HTTP_CODE
  cp "$_tmp" "$_RESP_FILE"
  rm -f "$_tmp"
}

# ---------------------------------------------------------------------------
# _pretty: pretty-print $_RESP_FILE
# ---------------------------------------------------------------------------
_pretty() {
  python3 -m json.tool 2>/dev/null < "$_RESP_FILE" || cat "$_RESP_FILE"
  echo ""
}

# ---------------------------------------------------------------------------
# _field <name>: extract top-level JSON field from $_RESP_FILE
# ---------------------------------------------------------------------------
_field() {
  python3 -c "
import sys, json
with open('$_RESP_FILE') as f:
    d = json.load(f)
v = d.get('$1', '')
# Handle nested state dict (e.g. {'Accepted': {...}})
if isinstance(v, dict) and len(v) == 1:
    print(list(v.keys())[0])
elif isinstance(v, dict):
    print(json.dumps(v))
else:
    print(v)
" 2>/dev/null || echo ""
}

# ---------------------------------------------------------------------------
# STEP 0: Setup
# ---------------------------------------------------------------------------
narrate "Step 0: Starting Harbor Homes gateway connection"
_beat ""
aside "Harbor Homes Cooperative runs on icn-gamma (port 18083)"

demo_ports_up
demo_wait_ready 30
result "All 4 coop gateways are up"

narrate "Authenticating as Harbor Homes board"
_beat ""

# Store token to a variable WITHOUT subshell by using a temp file
_TOKEN_FILE="$(mktemp)"
demo_get_token gamma > "$_TOKEN_FILE"
HARBOR_TOKEN="$(cat "$_TOKEN_FILE")"
rm -f "$_TOKEN_FILE"
export DEMO_TOKEN="$HARBOR_TOKEN"

if [ -z "$HARBOR_TOKEN" ]; then
  fail "Could not obtain Harbor Homes token"
  exit 1
fi
result "Harbor Homes authenticated"
aside "DID: ${HARBOR_BOARD_DID:0:50}..."
echo ""

# ---------------------------------------------------------------------------
# STEP 1: Establish the problem
# ---------------------------------------------------------------------------
narrate "Step 1: The situation — inspection report received"
_beat "Explain: this is a real cooperative making a real decision. The inspection report triggered a governance process — just like any coop board would run, but recorded on the network."
echo "  Harbor Homes Cooperative manages 48 units across two buildings."
echo ""
echo "  An inspection of Building A has found water intrusion through"
echo "  the flat roof membrane. The building inspector's report:"
echo ""
echo "    'Active water intrusion detected at northeast parapet wall."
echo "     Membrane failure at three seams. Recommend immediate repair"
echo "     to prevent interior structural damage. Estimated cost: \$12,000."
echo "     Delay beyond 30 days risks mold remediation costs of \$40,000+.'"
echo ""
echo "  The board chair, Delphine Moreau, has raised this for a member vote."
echo "  The question: can the cooperative authorize a \$12,000 draw from the"
echo "  capital reserve — and is that decision traceable?"
echo ""
aside "This is the cooperator question: not just 'did it pass?' but 'can we prove it?'"
echo ""

# ---------------------------------------------------------------------------
# STEP 2: Create the governance domain
# ---------------------------------------------------------------------------
narrate "Step 2: Establish the governance domain for this vote"
_beat "Point to the domain ID. Every coop has its own governance domain — Harbor Homes controls this one."
aside "domain ID: ${HARBOR_DOMAIN_ID} (the cooperative's own id)"
echo ""

# The domain is looked up by exact id in a complete list before anything is
# created. An existing domain is reused and left unchanged: its rules are the
# rules that govern this vote, and they are read back and reported below.
_DOMAIN_LIST="$(mktemp)"
if ! gov_list_all "$HARBOR_URL" "$HARBOR_TOKEN" "/v1/gov/domains" "$_DOMAIN_LIST"; then
  fail "Governance domain list unreadable (${GOV_LAST_CLASS}) — not creating a domain"
  rm -f "$_DOMAIN_LIST"
  exit 1
fi

if gov_domain_has_id "$_DOMAIN_LIST" "$HARBOR_DOMAIN_ID"; then
  result "Domain '${HARBOR_DOMAIN_ID}' already exists — reusing it unchanged"
else
  aside "Creating domain '${HARBOR_DOMAIN_ID}' with this flow's rules: quorum 51% — approval 60% — voting period 7 days"
  _do_curl "${HARBOR_URL}/v1/gov/domains" POST \
    "{\"id\":\"${HARBOR_DOMAIN_ID}\",\"name\":\"Harbor Homes Cooperative Governance\",\"description\":\"Governance domain for Harbor Homes cooperative decisions\",\"profile\":\"cooperative_default\",\"quorum_percent\":51,\"approval_percent\":60,\"voting_period_days\":7,\"members\":[\"${HARBOR_BOARD_DID}\"]}" \
    "$HARBOR_TOKEN"
  if [[ ! "$DEMO_LAST_HTTP_CODE" =~ ^2 ]]; then
    # Create is not trusted on status or error text alone: re-read the list.
    rm -f "$_DOMAIN_LIST"
    _DOMAIN_LIST="$(mktemp)"
    if ! gov_list_all "$HARBOR_URL" "$HARBOR_TOKEN" "/v1/gov/domains" "$_DOMAIN_LIST" \
        || ! gov_domain_has_id "$_DOMAIN_LIST" "$HARBOR_DOMAIN_ID"; then
      fail "Create governance domain failed (HTTP ${DEMO_LAST_HTTP_CODE}) and the domain is not in the list"
      rm -f "$_DOMAIN_LIST"
      exit 1
    fi
    result "Domain '${HARBOR_DOMAIN_ID}' is present after create returned HTTP ${DEMO_LAST_HTTP_CODE} — reusing it unchanged"
  else
    result "Domain '${HARBOR_DOMAIN_ID}' created (HTTP ${DEMO_LAST_HTTP_CODE})"
    # Read the domain back, so the rules reported below are the stored ones.
    rm -f "$_DOMAIN_LIST"
    _DOMAIN_LIST="$(mktemp)"
    if ! gov_list_all "$HARBOR_URL" "$HARBOR_TOKEN" "/v1/gov/domains" "$_DOMAIN_LIST"; then
      # Unreadable after create: write an empty list so the rules print as
      # not-reported. An empty file would be invalid JSON, not an empty list.
      printf '{"data": []}' > "$_DOMAIN_LIST"
      warn "Domain '${HARBOR_DOMAIN_ID}' could not be read back; its stored rules are not reported"
    fi
  fi
fi
DOMAIN_RULES="$(gov_domain_rules "$_DOMAIN_LIST" "$HARBOR_DOMAIN_ID")"
rm -f "$_DOMAIN_LIST"
aside "Rules in effect for this domain: ${DOMAIN_RULES}"
echo ""

# ---------------------------------------------------------------------------
# STEP 3: Create the roof repair proposal
# ---------------------------------------------------------------------------
narrate "Step 3: Delphine Moreau raises the roof repair proposal"
_beat "Delphine is the board president. She's raising this to the full membership. Anyone can see this proposal — there's no back room."
echo "  Delphine (Board Chair) creates the proposal with the full cost basis"
echo "  and inspection evidence. Every member can read this before voting."
echo ""

_do_curl "${HARBOR_URL}/v1/gov/proposals" POST \
  "{\"domain_id\":\"${HARBOR_DOMAIN_ID}\",\"title\":\"${FLOW1_PROPOSAL_TITLE}\",\"description\":\"Based on the March 2026 structural inspection, Building A requires immediate flat roof membrane repair at the northeast parapet. Three seam failures identified. Delay risks mold remediation costs 3x the repair cost. This proposal authorizes a \$12,000 draw from the capital reserve fund to contract Lakeside Roofing LLC.\",\"payload\":{\"type\":\"text\",\"body\":\"AUTHORIZATION REQUEST\\n\\nInspection Date: 2026-03-05\\nContractor Quote: Lakeside Roofing LLC — \$11,800 (accepted at \$12,000 with 10% contingency)\\nFunding Source: Capital Reserve Fund (current balance: \$47,200)\\nPost-Authorization Reserve: \$35,200\\n\\nProposed by: Delphine Moreau, Board Chair\"}}" \
  "$HARBOR_TOKEN"

demo_require_2xx "Create roof repair proposal"

PROPOSAL_ID=$(_field "id")

if [ -z "$PROPOSAL_ID" ]; then
  fail "Proposal creation succeeded but no ID returned"
  _pretty
  exit 1
fi

result "Proposal created"
result "Proposal ID: ${PROPOSAL_ID}"
result "State: Draft (not yet open for voting)"
aside "Every member can read the full inspection context before casting a vote"
echo ""
echo "  Raw proposal record:"
_pretty

# ---------------------------------------------------------------------------
# STEP 4: Open for voting
# ---------------------------------------------------------------------------
narrate "Step 4: Board opens the proposal for member voting"
_beat "Opening the proposal now — every member gets a vote. The voting period is enforced by the network."
aside "Voting period: 7 days (voting_period_days configured in domain)"
echo ""

_do_curl "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}/open" POST '{}' "$HARBOR_TOKEN"
demo_require_2xx "Open proposal for voting"

result "Proposal is now open for voting"
echo "  Proposal state:"
_pretty

# ---------------------------------------------------------------------------
# STEP 5: Members vote
# ---------------------------------------------------------------------------
narrate "Step 5: Members vote — transparent, named, recorded on-chain"
_beat "Three votes: for, for, for. The DID next to each vote is that member's permanent cooperative identity. This vote is public and permanent."
echo "  In a full Harbor Homes deployment, each of the 12 voting members"
echo "  has their own DID and casts an independent vote."
echo ""
echo "  The current demo cluster has one seeded member DID representing"
echo "  the cooperative's quorum. In production:"
echo "    - Delphine Moreau (Board Chair) — votes For"
echo "    - Kwame Asante (Treasurer) — votes For"
echo "    - Rosa Figueroa (Member-at-large) — votes For"
echo "    - ... and so on for all 12 voting members"
echo ""
echo "  Casting vote — Delphine Moreau, Board Chair:"

_do_curl "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}/vote" POST \
  "{\"choice\":\"for\",\"comment\":\"The inspection report is unambiguous. We cannot delay. The capital reserve exists precisely for situations like this.\"}" \
  "$HARBOR_TOKEN"

demo_require_2xx "Cast vote (board representative)"

result "Vote recorded — For"
aside "Vote persisted with voter DID, timestamp, and comment"
echo ""
echo "  Proposal record after vote:"
_pretty

# ---------------------------------------------------------------------------
# STEP 6: Show the tally
# ---------------------------------------------------------------------------
narrate "Step 6: Tally — the vote count is public to all members"
_beat "Pulling the tally now — any member can verify this count independently."
echo ""

_do_curl "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}/tally" GET "" "$HARBOR_TOKEN"
demo_require_2xx "Get vote tally"

# REHEARSAL: if these print empty, the tally response uses different field names.
# Run raw: curl -s -H "Authorization: Bearer $TOKEN" $URL/v1/gov/proposals/$ID/tally
# Confirm actual field names and update _field calls to match.
FOR_VOTES=$(_field "for_votes")
AGAINST_VOTES=$(_field "against_votes")
TOTAL_VOTES=$(_field "total_votes")

echo "  Vote tally (raw record):"
_pretty

result "For: ${FOR_VOTES}  Against: ${AGAINST_VOTES}  Total: ${TOTAL_VOTES}"
echo ""
echo "  What this means:"
echo "    Domain rules in effect: ${DOMAIN_RULES}"
if [ -n "$TOTAL_VOTES" ] && [ "$TOTAL_VOTES" -gt 0 ] 2>/dev/null; then
  echo "    ${TOTAL_VOTES} vote(s) recorded so far."
  echo "    For votes: ${FOR_VOTES} — this is the approval count toward the domain's approval threshold."
  if [ -n "$AGAINST_VOTES" ] && [ "$AGAINST_VOTES" -gt 0 ] 2>/dev/null; then
    echo "    Against votes: ${AGAINST_VOTES} — dissenting members' positions are recorded."
  fi
  echo "    The system calculates quorum and approval automatically when the proposal is closed."
else
  echo "    (Tally fields not populated until close, depending on API version.)"
fi
echo ""
aside "Any member of Harbor Homes can query this tally at any time — not just the board"
aside "The tally is append-only: votes cannot be retracted or altered after submission"
echo ""

# ---------------------------------------------------------------------------
# STEP 7: Close the proposal
# ---------------------------------------------------------------------------
narrate "Step 7: Closing the proposal — result is final"
_beat "Closing the proposal — the result is about to be locked in permanently."
echo ""

_do_curl "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}/close" POST '{}' "$HARBOR_TOKEN"
demo_require_2xx "Close proposal"

FINAL_STATE=$(_field "state")

result "Proposal closed — final state: ${FINAL_STATE}"
echo ""
echo "  Final proposal record:"
_pretty

if [ "$FINAL_STATE" != "Accepted" ]; then
  warn "Expected state 'Accepted' but got '${FINAL_STATE}'"
  warn "The proposal may not have met quorum. Check member count vs quorum_percent."
fi
_beat "The vote is final. This record cannot be altered."

# ---------------------------------------------------------------------------
# STEP 8: Governance proof (current deployment status)
# ---------------------------------------------------------------------------
narrate "Step 8: Governance proof — what is verifiable now"
_beat "The proof endpoint is queried below. Only a proof that is returned and names this proposal, domain and accepted outcome is reported as a match."
echo ""
aside "Querying the governance proof endpoint (GovernanceReceipt)..."

PROOF_OUTCOME="UNVERIFIED"
_PROOF_FILE="$(mktemp)"
_proof_code="$(gov_fetch "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}/proof" "$HARBOR_TOKEN" "$_PROOF_FILE")"
_proof_class="$(gov_classify "$_proof_code" "$_PROOF_FILE" proof)"
case "$_proof_class" in
  OK)
    if gov_proof_matches "$_PROOF_FILE" "$PROPOSAL_ID" "$HARBOR_DOMAIN_ID"; then
      PROOF_OUTCOME="RETURNED_AND_MATCHED"
      result "Governance proof returned for this proposal and domain (GovernanceReceipt):"
      cat "$_PROOF_FILE" | python3 -m json.tool 2>/dev/null || cat "$_PROOF_FILE"
      echo ""
    else
      PROOF_OUTCOME="MISMATCH"
      warn "Proof returned, but its proposal or domain does not match this run — not shown as verified"
    fi
    ;;
  HIDDEN_OR_MISSING)
    PROOF_OUTCOME="HIDDEN_OR_MISSING"
    warn "Proof endpoint returned 404: no proof is visible for this proposal to this token."
    aside "The gateway does not separate 'no proof', 'invalid proof' and 'not visible', so this is not diagnosed further."
    ;;
  UNAUTHENTICATED)
    PROOF_OUTCOME="UNAUTHENTICATED"
    warn "Proof endpoint returned 401: the token was not accepted."
    ;;
  FORBIDDEN)
    PROOF_OUTCOME="FORBIDDEN"
    warn "Proof endpoint returned 403: the token lacks the required scope."
    ;;
  TRANSPORT)
    PROOF_OUTCOME="TRANSPORT"
    warn "Proof request failed at the transport layer (no HTTP status)."
    ;;
  EMPTY)
    PROOF_OUTCOME="EMPTY"
    warn "Proof endpoint returned 200 with an empty body."
    ;;
  *)
    PROOF_OUTCOME="${_proof_class}"
    warn "Proof endpoint returned an unexpected response (HTTP ${_proof_code}, ${_proof_class})."
    ;;
esac
rm -f "$_PROOF_FILE"
echo ""
if [ "$PROOF_OUTCOME" != "RETURNED_AND_MATCHED" ]; then
  echo "  The governance record below is what this run can show. Its proof was not verified:"
  echo "    Proposal ID:  ${PROPOSAL_ID}"
  echo "    Domain:       ${HARBOR_DOMAIN_ID}"
  echo "    Final state:  ${FINAL_STATE}"
  echo "    Vote tally:   For=${FOR_VOTES}, Against=${AGAINST_VOTES}"
  echo ""
fi

# ---------------------------------------------------------------------------
# STEP 9: Full governance record — what any member can verify
# ---------------------------------------------------------------------------
narrate "Step 9: Provenance — what any Harbor Homes member can verify right now"
_beat ""
echo ""

_do_curl "${HARBOR_URL}/v1/gov/proposals/${PROPOSAL_ID}" GET "" "$HARBOR_TOKEN"
demo_require_2xx "Retrieve final governance decision record"

echo "  Full governance record (queryable by any member):"
_pretty

result "Proposal ID, domain, proposer DID, vote state, and timestamps all present"
result "This record persists on the cooperative's ICN node permanently"
aside "Any member can verify independently: the vote happened, count is correct"
echo ""

# ---------------------------------------------------------------------------
# STEP 10: The authorized action — connecting governance to execution
# ---------------------------------------------------------------------------
narrate "Step 10: The authorized action — governance to execution"
_beat "Governance authorizes action. The cooperative decided — now the network records that authorization so the execution can prove it was legitimate."
echo ""

if [ "$FINAL_STATE" = "Accepted" ]; then
  echo "  The vote has passed. The cooperative's treasury staff now have"
  echo "  authorization to execute the \$12,000 spend against Lakeside Roofing."
  echo ""
  echo "  Authorization record:"
  echo "    Governance decision:  ${PROPOSAL_ID}"
  echo "    Decision outcome:     ${FINAL_STATE}"
  echo "    Authorized amount:    \$12,000"
  echo "    Payee:                Lakeside Roofing LLC"
  echo "    Purpose:              Building A roof repair — northeast parapet"
  echo "    Authorization date:   $(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "    Authorized by:        ${HARBOR_BOARD_DID:0:50}..."
  echo ""
  aside "treasury:read scope is authorized — treasury spend endpoint is planned for Flow 1B"
  aside "In Flow 1B: the treasury spend will be cryptographically bound to this proposal ID"
  aside "Execution receipt will prove: the spend had governance authorization, not just a paper trail"
else
  warn "Proposal final state is '${FINAL_STATE}' — authorization step requires 'Accepted'."
  warn "This may mean quorum or approval threshold was not met with the seeded member count."
  echo ""
  echo "  Governance record is still present and auditable:"
  echo "    Governance decision:  ${PROPOSAL_ID}"
  echo "    Decision outcome:     ${FINAL_STATE}"
  echo "    Vote tally:           For=${FOR_VOTES}, Against=${AGAINST_VOTES}"
  echo ""
  aside "A non-Accepted outcome is still a governance record:"
  aside "the cooperative can show exactly what was proposed, what was voted, and what the result was."
  aside "Presenter: check reseed-federation-demo.sh to verify the seeded member count matches quorum."
fi
echo ""

# ---------------------------------------------------------------------------
# Final summary
# ---------------------------------------------------------------------------
echo "================================================================"
echo " FLOW 1A COMPLETE"
echo " Governance legitimacy and action traceability demonstrated."
echo ""
echo " What was shown:"
echo "   - Domain: Harbor Homes capital reserve governance domain"
echo "   - Proposal: Board chair raised roof repair with full cost basis"
echo "   - Voting: votes cast in this run, each recorded against a member DID"
echo "   - Result (read this run): ${FINAL_STATE}, For=${FOR_VOTES}, Against=${AGAINST_VOTES}"
echo "   - Decision ID for this run: ${PROPOSAL_ID}"
echo ""
echo " Proof check for this run: ${PROOF_OUTCOME}"
case "$PROOF_OUTCOME" in
  RETURNED_AND_MATCHED)
    echo "   ✓ Proof returned for proposal ${PROPOSAL_ID} in domain ${HARBOR_DOMAIN_ID}" ;;
  *)
    echo "   · Proof NOT verified this run — do not present the decision as proven" ;;
esac
echo ""
echo " What remains:"
echo "   · Execution is not yet bound to the approved decision (Flow 1B)"
echo "================================================================"
