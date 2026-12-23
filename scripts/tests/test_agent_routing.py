#!/usr/bin/env python3
"""Routing scenarios over the registry triggers in ops/state/truth/agents.json (STATIC).

Each scenario is a task phrase, the agent whose registry triggers must match it, and the agents that must not.
A trigger matches as a case-insensitive whole phrase. This pins the routing table at the drawn boundaries
(security vs identity, reviewer vs guardian, CCL, ledger code vs economics review, trust vs identity) so a
registry edit that moves one shows up as a test change.

What it proves: which agents' REGISTRY TRIGGERS a phrase hits. What it does not prove: that a parent model
selects that agent. Selection reads the front-matter `description`, not these triggers, and is a model's
judgement. Overlaps declared in `routing_overlaps` are asserted as overlaps, so resolving one must update this
file in the same change.

Run: python3 scripts/tests/test_agent_routing.py
"""
from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REG = json.loads((ROOT / "ops/state/truth/agents.json").read_text())
# The agents Claude Code loads from .claude/agents; the other surfaces route on their own.
AGENTS = [a for a in REG["agents"] if "claude" in a["surfaces"]]
FAIL: list[str] = []

# (phrase, must match, must not match)
SCENARIOS = [
    # security vs identity
    ("review JWT expiry and audience validation in the gateway", {"icn-security-reviewer"}, {"icn-identity-iam-advisor"}),
    ("design key rotation for the keystore", {"icn-identity-iam-advisor"}, {"icn-security-reviewer"}),
    ("check the replay attack window in SignedEnvelope handling", {"icn-security-reviewer", "icn-gossip-net"}, {"icn-identity-iam-advisor"}),
    # reviewer vs guardian (the literal "invariant check" overlap is declared and asserted as such)
    ("PR review of the staged changes", {"icn-code-reviewer"}, {"icn-invariants-guardian"}),
    ("pre-merge review against the determinism invariant", {"icn-invariants-guardian"}, {"icn-code-reviewer"}),
    ("run an invariant check", {"icn-code-reviewer", "icn-invariants-guardian"}, set()),
    # CCL is split between two agents today
    ("CCL contracts and their settlement effect", {"icn-economist"}, {"icn-governance-advisor"}),
    ("CCL semantics for a new clause in icn-ccl", {"icn-governance-advisor"}, {"icn-economist"}),
    # ledger code vs economics review
    ("change JournalEntry construction in icn-ledger", {"icn-economics-advisor"}, {"icn-economist"}),
    ("regulatory terminology review of a member notice", {"icn-economist"}, {"icn-economics-advisor"}),
    # trust vs identity
    ("TrustPolicyOracle rate limit for a federation treaty", {"icn-trust-federation-advisor"}, {"icn-identity-iam-advisor"}),
    # planner and implementer
    ("task breakdown and merge ordering for three PRs", {"icn-planner"}, {"icn-rust-core"}),
    ("Rust implementation of an actor runtime change", {"icn-rust-core"}, {"icn-planner"}),
    # ops, tests, design, mobile, architecture
    ("release readiness and pre-deployment checks", {"icn-ops"}, {"icn-architect"}),
    ("write tests with icn-testkit for a multi-node convergence test", {"icn-test-generator"}, {"icn-rust-core"}),
    ("WCAG accessibility audit of the receipt UI", {"icn-design-advisor"}, {"icn-mobile-advisor"}),
    ("CoopWallet screen in sdk/react-native", {"icn-mobile-advisor"}, {"icn-design-advisor"}),
    ("crate boundary for a cross-crate refactor", {"icn-architect"}, {"icn-rust-core"}),
]


def matches(phrase: str) -> set[str]:
    hit = set()
    for a in AGENTS:
        for t in a.get("routing_triggers", []):
            if re.search(r"(?<![\w/-])" + re.escape(t.lower()) + r"(?![\w/-])", phrase.lower()):
                hit.add(a["name"])
    return hit


def check(desc, cond, detail=""):
    print(("  ok   " if cond else "  FAIL ") + desc + ("" if cond else f" :: {detail}"))
    if not cond:
        FAIL.append(desc)


names = {a["name"] for a in AGENTS}
covered: set[str] = set()
for phrase, must, must_not in SCENARIOS:
    got = matches(phrase)
    covered |= must
    check(f"{phrase!r} -> {sorted(must)}", must <= got and not (must_not & got),
          f"matched {sorted(got)}; must {sorted(must)}; must not {sorted(must_not)}")

check("every registered agent is the expected owner of at least one scenario", names <= covered, f"uncovered {sorted(names - covered)}")

declared = {c["concept"] for c in REG.get("routing_overlaps", [])}
check("the two overlaps these scenarios assert are still declared in the registry", {"invariant check", "CCL"} <= declared, f"declared {sorted(declared)}")

print(f"\n{'FAIL' if FAIL else 'ok'}: {len(SCENARIOS)} scenarios, {len(FAIL)} failing")
sys.exit(1 if FAIL else 0)
