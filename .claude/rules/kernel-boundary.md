---
paths:
  - "icn/crates/icn-gossip/**"
  - "icn/crates/icn-net/**"
  - "icn/crates/icn-gateway/**"
  - "icn/crates/icn-ledger/**"
  - "icn/crates/icn-core/**"
  - "icn/crates/icn-kernel-api/**"
  - "icn/crates/icn-store/**"
---

# Kernel Crate Boundary Rules

The class of every crate, and the recorded boundary exceptions, are in
`scripts/firewall-taxonomy.toml` (single source of truth; sync-checked in CI). This rule loads for
several crates of different classes, so read the class before applying the prohibitions below:

| Class (examples that load this rule) | What it means for your edit |
|---|---|
| **kernel** (`icn-core`, `icn-net`, `icn-gossip`, `icn-store`, `icn-kernel-api`) | The prohibitions below apply strictly. |
| **api-shell** (`icn-gateway`) | Domain coupling is pinned and shrink-only (`strict_shell_import_violations`). Add no new domain import or domain-type reference; the existing ones are debt, not precedent. |
| **domain** (`icn-ledger`) | Not a kernel crate: it may use kernel APIs. Protect the other direction: never make a kernel or substrate crate depend on it, and keep its economic semantics out of kernel-api types. |

The meaning firewall applies strictly to kernel crates; the rest of this page is written for them.

## Forbidden

- **NEVER** import domain crates (full list in the taxonomy): `icn-trust`, `icn-governance`, `icn-ledger`, `icn-ccl`, `icn-compute`, `icn-entity`, `icn-community`, `icn-federation`, `icn-steward`, `icn-coop`, `icn-commons`, `icn-zkp`
- **NEVER** reference domain types: `TrustClass`, `TrustGraph`, `GovernanceRole`, `MembershipTier`
- **NEVER** hardcode domain thresholds: `if score >= 0.7`, `if tier == "premium"`
- **NEVER** reconstruct domain semantics from `ConstraintSet` fields
- **NEVER** create bridge/adapter layers between constraints and domain types

## Required

- Use `PolicyOracle::evaluate()` for authorization decisions
- Use `ConstraintSet` fields directly (not mapped to domain enums)
- Use `ErrCode` for protocol-level rejections
- Test with `AllowAllOracle`/`DenyAllOracle`/custom test oracles

## Correct Pattern

```rust
let decision = oracle.evaluate(&request);
let value = decision.constraints()
    .and_then(|c| c.specific_constraint)
    .unwrap_or(sensible_default);
```

## Quick Verification

```bash
# Honest, taxonomy-driven check (fails on violations):
bash scripts/check-meaning-firewall.sh

# Raw grep equivalent — should produce NO output (kernel class only;
# meaning_firewall.rs is excluded because it holds pattern literals):
grep -rn --exclude=meaning_firewall.rs 'use icn_trust::' icn/crates/icn-{net,gossip,store,kernel-api,core}/src/
```

Do not extend that grep to `icn-gateway` or `icn-ledger`: the gateway has pinned `use icn_trust::`
imports by design, so the grep would report violations that are not the rule.
