---
name: icn-dev
description: >
  ICN development companion for the InterCooperative Network Rust monorepo. Use when
  working on ICN code, docs, deployment, or protocol design. Provides crate-aware routing
  to specialist agents (icn-architect, icn-economist, icn-economics-advisor, icn-trust-federation-advisor, icn-ops), enforces project conventions,
  and resolves current facts from their registered owners instead of carrying a snapshot.
  Triggers on: any ICN crate names, "cooperative contract", "mutual credit", "governance",
  "gossip", "K3s", "icn-dev", "ops/mcp", "Sprint", "demo flow", "CCL", "federation",
  "DID", "ledger", "trust graph", "icnd", "icnctl".
version: 0.1.0
truth_contract:
  canonical_sources:
    - ops/state/sprint/current.json     # sprint cadence and board lineage only (live-read when asked)
    - ops/state/truth/agents.json       # agent routing table
    - ops/state/config/repo-map.json    # cluster topology, workspace structure
  live_load_required:
    - "cat \"$(git rev-parse --show-toplevel)/ops/state/sprint/current.json\""
    - "git branch --show-current"
  examples_only: []
  never_hardcode:
    - sprint number (always read from current.json)
    - cluster IPs (read from repo-map.json)
    - PR numbers or branch names
    - demo flow status (live query: /icn-demo-check or kubectl)
---

# ICN Dev Skill — Routing and Context Layer

This skill is the routing and context layer for ICN development sessions. It routes to specialist agents and enforces conventions. It holds no project state: a current fact is read from the owner `ops/state/truth/sources.json` names.

## Core Principle

Every ICN request passes through three questions:
1. **Which domain?** Code architecture / economics / deployment / docs / planning
2. **Which agent?** Route to the specialist with the right mental model
3. **What is the current state?** Find the fact's owner in `ops/state/truth/sources.json` and query it live before acting

## Specialist Routing

| Domain | Route to | When |
|--------|----------|------|
| Crate boundaries, kernel/app separation, public API, refactors, ADRs, protocol shape, concurrency | **icn-architect** | Anything touching crate structure or protocol design |
| CCL, mutual-credit invariants, treasury, mana, regulatory terminology, economic invariants | **icn-economist** | Economic policy, invariants and vocabulary |
| `icn-ledger`, `apps/ledger`, commons credit, `JournalEntry`, settlement code, `EarningTracker` | **icn-economics-advisor** | Ledger and commons-credit code changes |
| `icn-trust`, `icn-federation`, `TrustPolicyOracle`, trust scores, federation treaties | **icn-trust-federation-advisor** | Trust-graph and inter-cooperative federation work |
| K3s cluster, pods, demo flows, CI, release readiness, ops/mcp, disk space | **icn-ops** | Anything touching deployment or demo validation |
| Cross-cutting: feature trace, audit, state sync | **/icn-trace, /icn-audit, /icn-state-sync** | Use the commands directly |

**When in doubt:** Use **icn-architect** as the default. It has the broadest view and can re-route. The full routing table (every specialist, its triggers and exclusions) is `ops/state/truth/agents.json`; the rows above are only the common entry points.

## Project State (query on demand)

**Never trust a snapshot in this file, and do not run a status dump by ritual.** Query only what the
task needs, from the owner:

- Sprint cadence and board lineage only: `ops/state/sprint/current.json`.
- Branch, PR, review and CI state: live `git` and `gh` for the specific item. If the task or the
  branch is local-only, make no remote query and report that the remote state was not checked.
- Cluster endpoints and workspace layout: `ops/state/config/repo-map.json`.
- Unpublished local work is real work. A branch that GitHub does not list may be the live one.

## Convention Enforcement

When working in this skill context, enforce:

1. **Branch discipline** — always verify `git branch --show-current` before editing. ICN uses feature branches.
2. **Regulatory terminology** — immediately flag and suggest replacement for: payment, currency, wallet, token, blockchain, transaction fee.
3. **Kernel/app boundary** — crate classes and boundary exceptions are declared in `scripts/firewall-taxonomy.toml`; flag a change that adds a dependency edge or vocabulary the class forbids, and run `/firewall-check`. Do not rely on a crate list in a prompt.
4. **Test coverage** — new logic in any crate must have tests. Flag if missing.
5. **Provenance required** — any JournalEntry creation must have provenance set. Flag if empty/None.

## Crate Quick Reference

Crate membership and class are owned by `scripts/firewall-taxonomy.toml`; the workspace itself is
`cargo metadata --no-deps --format-version 1` run from `icn/`. Binaries live under `icn/bins/`.
Do not copy a crate list here: the last copy omitted `icn-kernel-api` and mis-classed domain crates as
kernel. For the crates and checks relevant to given paths use
`python3 scripts/generate-agent-context-spine.py --brief <paths>`.

## Reference Files

**In-repo sources.** Resolve the owner for the question you are actually asking; do not treat
this list as a truth root. `ops/state/truth/sources.json` is the arbiter — if it disagrees with
anything below, it wins. Paths are relative to `$(git rev-parse --show-toplevel)`:

- Truth-owner map: `ops/state/truth/sources.json`
- Sprint cadence: `ops/state/sprint/current.json` (cadence only — not "what is being worked on now")
- ADRs: `docs/adr/` (canonical; `ops/state/decisions/` is a redirect)
- Architecture: `docs/ARCHITECTURE.md`
- Planning: `docs/planning/` and `docs/strategy/`

Do not load `docs/STATE.md` or `docs/PHASE_PROGRESS.md` to answer "where is the project" — they
are history/evidence, consulted only when the question needs them. Current work is a live query
(`gh issue list`, `gh pr list`); see `.agents/skills/icn-preflight/SKILL.md`.

## Commands

- `/icn-trace` — map a feature across crates, routes, tests, docs
- `/icn-audit` — security, trust, and regulatory audit of a code path
- `/icn-demo-check` — full demo readiness check with live cluster queries
- `/icn-state-sync` — sync state docs and flag stale documentation

## Operating Rules

1. **Resolve before reasoning.** Before an architectural recommendation, find the owner of each fact you rely on in `ops/state/truth/sources.json` and read it; do not reason from first principles about what has been built, and do not carry a sprint number or a status from memory.
2. **Regulatory framing is not optional.** The Sovereign Tech Fund grant and cooperative framing depend on clean terminology. Flag violations in code review even when they seem cosmetic.
3. **Specialists don't talk to each other by default, and one is usually enough.** Start with the single specialist the table names for the files being changed; do not send the same prompt to `icn-economist` and `icn-economics-advisor`. Involve a second only for a distinct question (e.g. a ledger code change that also alters a CCL invariant or the Merkle-DAG shape: `icn-economics-advisor` for the code, `icn-economist` for the invariant, `icn-architect` for the shape). The router is provisional: if the table does not settle it, ask `icn-architect` or the orchestrator.
4. **ops/mcp dirty state blocks session continuity.** If icn-dev has uncommitted ops/mcp changes, recommend committing before doing other work. The event bus and decision log aren't trustworthy with dirty state.
5. **Four demo flows are the acceptance criteria.** "Done" means the relevant demo flows pass. Code that compiles but breaks a demo flow is not done.
6. **Build-storage pressure is investigated, not reflexively cleaned.** Before a long build, check free space on the filesystem that backs the Cargo target directory (resolve the directory from the build configuration, do not assume one) and what holds the space. Removing build artifacts costs a full rebuild and may remove another session's cache, so it belongs to the host owner's reclaim mechanism, not to this skill. `cargo clean` is for a demonstrably corrupted incremental cache, not for disk pressure.
