#!/usr/bin/env bash
# Prove the audit authentication boundary on a fresh loopback gateway.
# A registry-only decision has no tenant-bearing governance receipt. Share
# the economic demo's voted fixture, its local-only gates and its cleanup.
# ICND, ICNCTL and ICN_GW_PORT have the same meaning in both demos.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
bash "$ROOT/scripts/local_economic_receipt_chain_demo.sh" --check-auth
echo "RESULT: PASS (audit-verify authentication only)"
