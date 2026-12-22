---
name: watch-ci-and-advance
description: Monitor CI as a queue system. Advance other ready work while waiting. Report gate deltas, not polls.
argument-hint: "[PR number | run ID]"
user-invocable: true
allowed-tools: "Bash"
truth_contract:
  canonical_sources:
    - ops/state/truth/policy.json       # required_checks, non_blocking_checks, admin_bypass
  live_load_required:
    - "gh run list --limit 5 --json databaseId,status,name,conclusion,createdAt"
    - "gh pr checks <N> --required --json name,bucket,state,workflow"
  examples_only: []
  never_hardcode:
    - required check set or count (read from ops/state/truth/policy.json#merge.required_checks or branch protection API)
    - runner identity or address
    - how long a check normally takes (read recent run history instead)
---

Treat CI as a queue. While it runs, do useful work that does not touch the branch under test, and
report only meaningful state changes.

This skill reads and reports. It never merges, rebases, force-pushes, retargets, re-runs or cancels
anything. Readiness is the `icn-merge-pr` outcome (`/merge-pr`), not anything printed here.

## Phase 1: Assess the queue

```bash
gh run list --limit 5 --json databaseId,status,name,conclusion,createdAt,headSha \
  --jq '.[] | "\(.databaseId) \(.name) \(.status) \(.conclusion // "-") \(.headSha[0:9])"'
```

Classify each run by what it is, not by how long it has waited:

| Observation | Meaning | Action |
|---|---|---|
| `in_progress` | Running. | Productive wait. |
| `queued`, short | Normal start-up. | Wait. |
| `queued`, long | Possible runner contention. | Report the age and the run id. Keep working. Do not infer failure. |
| `completed` + `failure`/`timed_out` | Evidence, not queue starvation. | Inspect the failing job (`gh run view <id> --log-failed`), not the whole log. |
| `completed` + `cancelled` | Superseded or killed. Not a pass, not a test failure. | Check whether the head moved; re-run only if the maintainer asks. |
| `completed` + `skipped` | The job did not execute. | Never count as verification. See below. |

A long-queued required check is a **pending** state. It is reported as pending and the work moves
on. It does not authorize an administrative override: that is a human maintainer's decision under
the ADR named in `policy.json#merge.admin_bypass`, whose conditions include a defined set of in-scope
checks and local verification. Name the ADR and stop there.

## Phase 2: Advance other work (nothing that mutates a branch under test)

In order of value:

1. **Read-only review of other PRs** (diff, review threads, failing-job logs).
2. **Scoped local verification of a branch in its own worktree** (no push).
3. **Static documentation and tooling work** in a separate worktree.
4. **Look for failures already on the default branch** (`gh run list --branch <default-branch>`): they may explain a red check that is not yours.

Not on this list: rebasing, force-pushing, retargeting, or re-running another PR's CI to fill the
time. Those change heads, and a changed head invalidates the review and CI evidence about the old one.

## Phase 3: Report required gates as deltas

Resolve the required set against the PR's actual base branch, then print only what changed:

```bash
gh pr checks <N> --required --json name,bucket,state,workflow \
  --jq '.[] | "\(.name)\t\(.bucket)\t\(.state)"'
```

Interpretation (the `bucket` field normalizes `state`):

- `pass`: that check passed on this head. It says nothing about checks that were not required.
- `fail`: required check failed. Blocks.
- `pending`: queued or running. Not satisfied.
- `skipping`: the check did not run. **Not a pass.** A workflow filtered out by changed paths reports
  green without running its tests; do not claim the area was qualified from a green row. Look at the
  workflow's path filter and at which job actually ran the code you changed.
- `cancel`: not a pass.
- **No rows at all** for a PR that targets a non-default branch means required checks could not be
  determined from the default branch's protection. State "readiness unknown", never "green".

Also compare each check's head SHA with the PR's current head (`gh pr view <N> --json headRefOid`).
A pass recorded against an older head is stale.

```
[CI delta] <check>: pass (was pending)  head=<sha9>
[CI delta] <check>: still running
[CI delta] required set for base <branch>: unavailable -> readiness unknown
```

## Phase 4: Hand off to the merge primitive

When every required check is `pass` on the current head, run `/merge-pr <N>` to get the evaluator's
verdict and, if it is READY, ask the maintainer. If a required gate fails, use `/fix-ci` or
`/fix-rust-lints` against the exact failing job. Failures of checks listed in
`policy.json#merge.non_blocking_checks` are reported as non-blocking, never silently dropped.

## Waiting without a loop

Never write `until ...; do sleep; done` around a check. Use the bounded helper, which fails fast on a
condition that can never become true and times out observably:

```bash
ops/scripts/icn-wait cmd --timeout 900 --label "pr-checks" -- gh pr checks <N> --required --watch
```

A timeout is a report ("still pending after 900s"), not a reason to change approach. Continue with
Phase 2 and check again at a meaningful event.

## Guardrails

- Do not poll blindly. Check, do advance work, check again at an event.
- Do not conflate non-blocking failures with merge blockers, and do not call a skipped or filtered check a pass.
- Do not repeat an unchanged status table. Print deltas.
- After a force-push or rebase by anyone, CI restarts for the new head and the old results are gone.
- Do not quote typical durations. They drift; read the recent run history when the number matters.
