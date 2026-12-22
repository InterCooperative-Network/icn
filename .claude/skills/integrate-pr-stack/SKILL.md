---
name: integrate-pr-stack
description: "Plan and sequence a batch or stack of PRs: dependency order, retargeting, rebases and local gates. Each merge is delegated to the merge-pr primitive."
argument-hint: "[PR numbers...] [--dry-run]"
user-invocable: true
allowed-tools: "Bash, Read"
truth_contract:
  canonical_sources:
    - ops/state/truth/policy.json       # required checks, merge strategy
  live_load_required:
    - "gh pr list --json number,title,headRefName,baseRefName,mergeable,mergeStateStatus"
    - "gh api repos/InterCooperative-Network/icn/branches/main/protection --jq '.required_status_checks.contexts'"
  examples_only: []
  never_hardcode:
    - PR numbers, branches, or merge order — resolve from GitHub at runtime
---

Sequencing for a batch of PRs or a stack whose members target each other's branches: which PR goes
first, what must be retargeted or rebased afterwards, and what local gate a rebased head must pass.
It does not decide readiness and it does not merge. Each merge is `/merge-pr <N>`, which runs
`icn-merge-pr` and needs the maintainer's explicit, per-PR authorization.

## Authority boundaries

- **Merge**: only through `/merge-pr`, per PR, after explicit authorization for that PR and head.
  This skill has no merge command of its own, no auto-merge, and no administrative override. A queued
  or stalled runner is a reason to report and advance other work, not an exception: an override of
  branch protection is a human maintainer's decision under the ADR named in
  `ops/state/truth/policy.json#merge.admin_bypass`.
- **Rewriting a published branch** (rebase plus force push) changes its head, so earlier review and
  CI results no longer describe it. It needs the maintainer's authorization for that specific branch.
- **Readiness** is the `icn-merge-pr` outcome. Do not rebuild it from `mergeStateStatus`.

## Step 0 — Drift check (a failure stops the run)

```bash
REPO_ROOT="$(git rev-parse --show-toplevel)"
OUT="$(mktemp)"
bash "${REPO_ROOT}/ops/scripts/what-matters-now.sh" --drift > "${OUT}" 2>&1
rc=$?
tail -n 20 "${OUT}"
[ "${rc}" -eq 0 ] || { echo "drift check failed (rc=${rc}): stop and report"; exit "${rc}"; }
```

## Steps

### Phase 1: Resolve and classify

Resolve every head from GitHub, never from a plan document:

```bash
gh pr list --json number,title,headRefName,baseRefName,mergeable,mergeStateStatus \
  --jq '.[] | {pr:.number, title:.title, head:.headRefName, base:.baseRefName, mergeable:.mergeable, state:.mergeStateStatus}'
```

Then read each candidate's evaluation (read-only): `icn-merge-pr check <N>`. A PR whose base is not
the default branch is **STACKED**: the evaluator refuses it by design, and that refusal is the
correct answer until its base has merged and it has been retargeted. For a stacked PR the required
checks of the *default* branch say nothing about readiness; if the base branch's own protection
cannot be read, report readiness as unknown.

### Phase 2: Determine merge order

1. Place each stacked PR after the PR it depends on.
2. Among independent PRs, smallest and least risky first.
3. If `--dry-run`, print the plan and stop.

### Phase 3: Integrate loop

For each PR in order:

1. **Evaluate and ask.** Run `/merge-pr <N>`. It reports the outcome and waits for per-PR authorization.
2. **After a merge**, refresh the remote-tracking default branch: `git fetch origin`. The steps below use `origin/<default-branch>`; do not merge it into whatever branch is checked out.
3. **Retarget** the next stacked PR onto the default branch (`gh pr edit <N> --base <default-branch>`), only after the PR it was stacked on has merged. A squash merge leaves the dependent branch carrying the old commits; the rebase below removes them.
4. **Rebase** a dependent branch only if the maintainer has authorized rewriting that branch:
   ```bash
   git fetch origin <branch>
   git rebase --onto origin/<default-branch> <old-base-sha> <branch>
   (cd "$(git rev-parse --show-toplevel)/icn" && cargo clippy -p <affected-packages> --all-targets -- -D warnings)
   git push --force-with-lease=<branch>:<sha-you-last-fetched> origin <branch>
   ```
   Resolve `<affected-packages>` with `/resolve-rust-targets`. Push only if verification passed.
5. The rebased head is a new head: previous review and CI evidence is invalidated for it. Say so.
6. **Log**: `#<N> merged` or `#<N> not merged: <outcome code>`.

### Phase 4: Finalize

```bash
git log --oneline -5 origin/<default-branch>
gh run list --branch <default-branch> --limit 3 --json status,conclusion,name,databaseId \
  --jq '.[] | "\(.databaseId) \(.name) \(.status) \(.conclusion)"'
```

Report what merged, what was rebased (and that each rebase invalidated earlier evidence), and the
state of CI on the default branch: running, passed or failed.

## Guardrails

- **Never trust branch names from plan docs.** Resolve from `gh pr view <N> --json headRefName`.
- **Verify every rebased head locally before pushing it,** from the Cargo workspace root. A rebase can pull in base-crate changes that break the branch.
- **Stacked PRs merge in dependency order.** Merge the base first, then retarget the dependent.
- **Never discard a failing command's status** behind a filter (`... | tail`, `|| true`). A failure followed by a successful filter is a failure.
- **Do not rewrite a branch to fill waiting time.** Use `/watch-ci-and-advance` for read-only advance work.

## Required and non-blocking checks

Owned by `ops/state/truth/policy.json` (`merge.required_checks` / `merge.non_blocking_checks`) and by
live branch protection for the branch being merged into. Read them at run time; never restate the sets
or their count here:

```bash
REPO_ROOT="$(git rev-parse --show-toplevel)"
python3 -c "import json,sys; m=json.load(open(sys.argv[1]))['merge']; print('required:', m['required_checks']); print('non-blocking:', m['non_blocking_checks'])" "${REPO_ROOT}/ops/state/truth/policy.json"
gh api repos/InterCooperative-Network/icn/branches/<base-branch>/protection --jq '.required_status_checks.contexts'
```

After several merges, expect CI on the default branch to run the full workspace build. That is normal
and not by itself a sign of regression.
