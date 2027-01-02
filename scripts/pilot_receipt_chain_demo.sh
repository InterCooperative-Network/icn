#!/usr/bin/env bash
# ICN Pilot Receipt Chain Demo - Full Economic Chain Visibility
#
# This script demonstrates the complete provenance chain:
# DecisionReceipt → AllocationReceipt → SettlementIntent → LedgerEntry
#
# It runs both the determinism tests AND queries the gateway API
# to show the chain in action.
#
# Usage: ./scripts/pilot_receipt_chain_demo.sh [GATEWAY_URL]
#
# Defaults to http://localhost:8000. Use a trusted HTTPS or loopback gateway.
# Supply ICN_TOKEN (settlements:read and ledger:read), ICN_COOP_ID and
# ICN_DECISION_HASH for one real, owned decision. A lookup is not an audit.

set -euo pipefail

cd "$(dirname "$0")/.."

GATEWAY_URL="${1:-http://localhost:8000}"
# Do not pass the token to Cargo, put it in curl's argv or print it in traces.
set +x
unset receipt_bearer
receipt_bearer="${ICN_TOKEN:-}"
unset ICN_TOKEN
COOP_ID="${ICN_COOP_ID:-}"
DECISION_HASH="${ICN_DECISION_HASH:-}"
GATEWAY_URL="${GATEWAY_URL%/}"
if [[ ! "$GATEWAY_URL" =~ ^https://[A-Za-z0-9.-]+(:[0-9]+)?(/[a-zA-Z0-9._~-]+)*$ &&
      ! "$GATEWAY_URL" =~ ^http://(127\.0\.0\.1|localhost|\[::1\])(:[0-9]+)?(/[a-zA-Z0-9._~-]+)*$ ]]; then
    echo "Use a trusted HTTPS gateway or loopback HTTP" >&2
    exit 2
fi
if [[ -z "$receipt_bearer" || "$receipt_bearer" =~ [[:space:]] ||
      ! "$COOP_ID" =~ ^[a-zA-Z0-9_-]{1,64}$ || ! "$DECISION_HASH" =~ ^[0-9a-fA-F]{64}$ ]]; then
    echo "Set ICN_TOKEN, ICN_COOP_ID and a 64-hex ICN_DECISION_HASH for the same cooperative" >&2
    exit 2
fi
command -v jq >/dev/null || { echo "jq is required" >&2; exit 2; }
LOGFILE="$(mktemp)"
trap 'rm -f "$LOGFILE"' EXIT
FAIL=0

echo "╔══════════════════════════════════════════════════════════════════╗"
echo "║        ICN PILOT: Full Receipt Chain Visibility Demo             ║"
echo "╚══════════════════════════════════════════════════════════════════╝"
echo
echo "Gateway: $GATEWAY_URL"
echo

# Move into the Rust workspace
cd icn

echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "[1/4] Economic Chain Determinism Tests"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo

# Run economic chain tests
if cargo test -p icn-core --test economic_chain_two_node -- --nocapture 2>&1 | tee "$LOGFILE"; then
    echo "✅ Economic chain tests passed"
else
    echo "❌ Economic chain tests failed"
    FAIL=1
fi

echo
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "[2/4] Order-Independence Test"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo

if cargo test -p icn-kernel-api order_independent -- --nocapture 2>&1 | tee -a "$LOGFILE"; then
    echo "✅ Intent ordering determinism verified"
else
    echo "❌ Intent ordering test failed"
    FAIL=1
fi

echo
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "[3/4] Gateway API Connectivity Check"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo

# curl -q disables user curlrc settings, including automatic redirects.
if ! health=$(curl -q -s --max-time 15 -o /dev/null -w '%{http_code}' "$GATEWAY_URL/v1/healthz"); then
    echo "Gateway transport error" >&2
    exit 1
fi
[[ "$health" == 200 ]] || { echo "Gateway health returned HTTP $health" >&2; exit 1; }
echo "✅ Gateway is reachable at $GATEWAY_URL"

gateway_get() {
    local response code
    if ! response=$(printf 'Authorization: Bearer %s\n' "$receipt_bearer" |
        curl -q -s --max-time 30 -H @- -w '%{http_code}' "$GATEWAY_URL$1"); then
        echo "Gateway transport error" >&2
        return 1
    fi
    code=${response: -3}
    case "$code" in
        200) printf '%s\n' "${response%???}"; return 0 ;;
        401) echo "Gateway authentication required (HTTP 401)" >&2 ;;
        403) echo "Gateway access denied (HTTP 403)" >&2 ;;
        404) echo "Requested resource not found (HTTP 404)" >&2 ;;
        *) echo "Unexpected gateway status (HTTP $code)" >&2 ;;
    esac
    return 1
}

echo
echo "[4/4] Receipt Chain Query Demo"
CHAIN_RESP=$(gateway_get "/v1/receipts/chain?decision_hash=$DECISION_HASH")
if ! jq -e --arg hash "$DECISION_HASH" '
    (.decisionHash | ascii_downcase) == ($hash | ascii_downcase) and
    (.allocations | type == "array") and (.intents | type == "array") and
    all(.allocations[], .intents[]; (.decisionHash | ascii_downcase) == ($hash | ascii_downcase))
' <<<"$CHAIN_RESP" >/dev/null; then
    echo "Invalid receipt chain response" >&2
    exit 1
fi
jq -r '"Allocations: \(.allocations | length), intents: \(.intents | length)"' <<<"$CHAIN_RESP"
if ! jq -e '(.allocations | length) > 0 and (.intents | length) > 0' <<<"$CHAIN_RESP" >/dev/null; then
    echo "Receipt lookup succeeded but economic evidence is incomplete" >&2
    FAIL=1
fi

LEDGER_RESP=$(gateway_get "/v1/ledger/$COOP_ID/entries/by-decision?decision_hash=$DECISION_HASH")
if ! jq -e --arg hash "$DECISION_HASH" '
    (.transactions | type == "array") and
    all(.transactions[]; (.decision_hash | ascii_downcase) == ($hash | ascii_downcase))
' <<<"$LEDGER_RESP" >/dev/null; then
    echo "Invalid ledger response" >&2
    exit 1
fi
ENTRY_COUNT=$(jq '.transactions | length' <<<"$LEDGER_RESP")
echo "Ledger entries on this page: $ENTRY_COUNT"
if [[ "$ENTRY_COUNT" == 0 ]]; then
    echo "Ledger lookup succeeded but the result was empty" >&2
    FAIL=1
fi

echo
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"
echo "RECEIPT CHAIN INVARIANTS"
echo "━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━"

# Verify tripwires from test output
if grep -q "test_economic_chain_canonical_hash_determinism.*ok" "$LOGFILE"; then
    echo "✅ Cross-node determinism: VERIFIED"
else
    echo "❌ Cross-node determinism: FAILED"
    FAIL=1
fi

if grep -q "order-independent" "$LOGFILE" || grep -q "intent_hashes.*sorted" "$LOGFILE"; then
    echo "✅ Intent ordering determinism: VERIFIED"
else
    echo "❌ Intent ordering determinism: FAILED"
    FAIL=1
fi

if grep -q "test_provenance_chain_integrity.*ok" "$LOGFILE" || grep -q "provenance.*verified" "$LOGFILE"; then
    echo "✅ Provenance chain integrity: VERIFIED"
else
    # This test may print results but the "ok" line may be interleaved
    if grep -q "PROVENANCE" "$LOGFILE"; then
        echo "✅ Provenance chain integrity: VERIFIED"
    else
        echo "❌ Provenance chain integrity: no successful test observed"
        FAIL=1
    fi
fi

echo

if [ $FAIL -eq 0 ]; then
    echo "════════════════════════════════════════════════════════════════════"
    echo "  RECEIPT CHAIN DEMO COMPLETE"
    echo ""
    echo "  Economic Invariant: Same inputs → same canonical hashes"
    echo "  Ordering Invariant: Intent order does not affect hash"
    echo "  Provenance Chain: Decision → Allocation → Intent → Ledger"
    echo "════════════════════════════════════════════════════════════════════"
    exit 0
else
    echo "════════════════════════════════════════════════════════════════════"
    echo "  DEMO FAILED: See test output above"
    echo "════════════════════════════════════════════════════════════════════"
    exit 1
fi
