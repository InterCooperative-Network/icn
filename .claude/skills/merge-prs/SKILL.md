---
name: merge-prs
description: Merge a batch of PRs one at a time by running the merge-pr primitive for each, in dependency order, after per-PR authorization.
argument-hint: "[PR numbers...] [--dry-run]"
user-invocable: true
allowed-tools: "Bash"
truth_contract:
  canonical_sources:
    - ops/state/truth/policy.json       # merge strategy, required checks, admin bypass rules
    - ops/state/truth/sources.json      # truth ownership map
  live_load_required:
    - "gh pr view <N> --json number,headRefName,baseRefName,mergeable,mergeStateStatus"
    - "gh api repos/InterCooperative-Network/icn/branches/main/protection --jq '.required_status_checks.contexts'"
  examples_only: []
  never_hardcode:
    - PR numbers or branch names
    - required check lists (query live or read policy.json)
    - sprint state
---

Ordering and bookkeeping for a batch of merges. Each merge itself is the `merge-pr` skill and the
`icn-merge-pr` executable; this skill owns the order and the report, and nothing about readiness.

For a stack whose PRs target each other's branches, use `/integrate-pr-stack` for the order and
retargeting, then come back here (or to `/merge-pr`) for each merge.

## Merge authorization boundary (non-negotiable)

**Never merge without explicit, per-PR maintainer authorization.** Green required checks are a
precondition for merging, not permission to merge. Authorization for one PR never carries to
another, and never survives a change of scope or of the PR head. If you have not been told to merge
*this* PR, stop after reporting readiness.

`ops/state/truth/policy.json` owns the merge strategy, the required-check set, and the admin-bypass
rules; live branch protection is the second authority. This skill owns neither: read both at run
time and never restate their contents or their count here.

There is no privileged path in this workflow. An administrative override of branch protection is a
human maintainer's decision under the ADR named in `policy.json#merge.admin_bypass`; a queued or slow
runner does not make it eligible, and an agent does not request it by argument.

## Step 0 — Drift check (a failure stops the batch)

```bash
REPO_ROOT="$(git rev-parse --show-toplevel)"
OUT="$(mktemp)"
bash "${REPO_ROOT}/ops/scripts/what-matters-now.sh" --drift > "${OUT}" 2>&1
rc=$?
tail -n 20 "${OUT}"
[ "${rc}" -eq 0 ] || { echo "drift check failed (rc=${rc}): stop and report"; exit "${rc}"; }
```

`--drift` checks local state only. Do not discard the script's output or its exit status: drift in
agent files means the tooling in use may itself be stale.

## Steps

1. **Resolve the PRs.** Use `$ARGUMENTS`; otherwise `gh pr list --json number,title,headRefName,baseRefName`.
   If there are none, stop.

2. **Resolve each head from GitHub, never from a plan:**
   ```bash
   gh pr view <N> --json number,title,headRefName,baseRefName,mergeable,mergeStateStatus
   ```
   A PR whose `baseRefName` is not the default branch is a stacked PR: leave it to `/integrate-pr-stack`.

3. **Order** smallest and least risky first; a PR never precedes the PR it depends on. If `--dry-run`, print the order and stop.

4. **For each PR in order, run `/merge-pr <N>`.** That skill evaluates readiness with
   `icn-merge-pr check`, reports the outcome verbatim, and merges only after the maintainer's word for
   *that* PR. Do not run a raw merge command from this skill, and do not re-derive readiness here: this
   skill used to carry a copy of the check classification, and the copy is what rotted (icn#2651).

5. **After each merge**, refresh the base and report. Do not rebase the remaining branches unless the
   maintainer has asked for that branch by name (see below).

6. **Final**: one line per PR.

## Rebasing a published branch

A rebase gives the branch a new head. Every earlier review and CI result described the old head and
is now evidence about a different commit; say so in the report. Pushing it rewrites remote history,
so it needs the maintainer's authorization for that branch, and it is never a way to occupy waiting
time.

```bash
git fetch origin <branch>
git rebase origin/<default-branch> <branch>   # names the branch: a bare rebase would rewrite whatever is checked out
# scoped verification from the Cargo workspace root, never the monorepo root
(cd "$(git rev-parse --show-toplevel)/icn" && cargo clippy -p <affected-packages> --all-targets -- -D warnings)
# only after verification passes and the push of this branch was authorized; pin the expected head
git push --force-with-lease=<branch>:<sha-you-last-fetched> origin <branch>
```

## Output format

```
#<first>  merged
#<second> not merged: <outcome code from icn-merge-pr>
#<third>  not evaluated: awaiting authorization
```

## Rules

- **No polling loops.** Check once, report, and advance other authorized work (`/watch-ci-and-advance`).
- **No tabular parsing.** Always `--json` with `jq` or `python3`.
- **`mergeStateStatus` alone is not a verdict.** Readiness is the `icn-merge-pr` outcome.
- **Always resolve the head branch from GitHub.** Never use plan-doc branch names directly.
- **Never discard a drift or readiness failure.** A failing command followed by a successful filter is a failure.

## Resolving the required-check set

This skill deliberately contains no required-check list and no check count. Resolve both at run time.

Verify live: `gh api repos/InterCooperative-Network/icn/branches/main/protection --jq '.required_status_checks.contexts'`
(for a base other than `main`, name that branch; an empty answer means readiness is unknown, not met).

Or read canonical: `python3 -c "import json; print(json.load(open('$(git rev-parse --show-toplevel)/ops/state/truth/policy.json'))['merge']['required_checks'])"`
