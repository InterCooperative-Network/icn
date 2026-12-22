---
name: push
description: Resolve targets, run scoped local gates, then push. The only sanctioned path for pushing Rust changes.
argument-hint: "[--skip-test]"
user-invocable: true
allowed-tools: "Bash"
truth_contract:
  canonical_sources:
    - ops/state/config/repo-map.json    # workspace root (cargo commands run from icn/)
    - ops/state/truth/policy.json       # validation_ladder, required gate sequence
  live_load_required:
    - "git branch --show-current"
    - "git diff --name-only $(git merge-base HEAD origin/main)..HEAD"
    - "cargo metadata --no-deps --format-version 1"   # package name resolution
  examples_only: []
  never_hardcode:
    - package names (always resolve via cargo metadata)
    - branch name
---

Gated push with scoped verification. Resolves affected packages first, runs the minimum sufficient
gate set, classifies any lint failures by known remediation class, then pushes.

## Publication gate (check before anything else)

A push publishes. Run this skill only when publication of this branch is authorized. Stop and report
instead of pushing when any of these holds:

- the task, the session instructions or the branch is marked local-only (for example
  `git config branch.<name>.pushRemote` names a guard value rather than a real remote);
- neither the authorized task nor the repository's publication contract (`AGENTS.md`) covers
  publishing this branch;
- the remote is not one the task approved for this content.

Never rewrite history on a remote from this skill. A force push is not an option here; a rebased
branch is published through the procedure in `/integrate-pr-stack`, with the maintainer's
authorization for that branch.

## Step 0 — Drift check

```bash
REPO_ROOT="$(git rev-parse --show-toplevel)"
CARGO_ROOT="${REPO_ROOT}/icn"                  # Cargo workspace root: all cargo commands run here
OUT="$(mktemp)"
bash "${REPO_ROOT}/ops/scripts/drift-check.sh" > "${OUT}" 2>&1
rc=$?
tail -n 5 "${OUT}"
echo "drift-check rc=${rc}"
```

A non-zero `rc` is a failure, not a hint: pushing while agent tooling has drift means CI may evaluate
your PR with stale policy. Fix the drift, or report it and stop. Do not pipe the script into `tail`
and ignore its status.

## Steps

1. **Confirm branch and status**:
   ```bash
   git branch --show-current
   git status --short
   ```

2. **Resolve touched packages** to determine verification scope:
   ```bash
   # Files changed on this branch
   git diff --name-only $(git merge-base HEAD origin/main)..HEAD

   # Map to workspace package names (never guess) — from CARGO_ROOT, never the monorepo root
   cd "${CARGO_ROOT}" && cargo metadata --no-deps --format-version 1 \
     | python3 -c "
   import sys, json
   md = json.load(sys.stdin)
   for p in md['packages']:
       root = p['manifest_path'].replace('/Cargo.toml','')
       print(f\"{p['name']:40s}  {root}\")
   " | sort
   ```

   Scope decision:
   - Changes in 1–3 packages → scoped commands (faster)
   - Changes include `bins/icnd/src/main.rs`, `lifecycle.rs`, or cross multiple crate boundaries → workspace-wide

3. **Run format check** (always workspace-wide, fast):
   ```bash
   cd "${CARGO_ROOT}" && cargo fmt --all --check
   ```

4. **Run clippy** (scoped if possible):
   ```bash
   cd "${CARGO_ROOT}"

   # Scoped (preferred — must use --all-targets to match CI):
   cargo clippy -p <pkg1> -p <pkg2> --all-targets -- -D warnings

   # Workspace (when cross-cutting):
   cargo clippy --workspace --all-targets -- -D warnings
   ```

   On failure, classify before fixing (see `fix-rust-lints` for canonical patterns):
   - `field_reassign_with_default` → struct update syntax
   - `use of deprecated` in tests → replace with recommended API
   - Overflow/underflow in time math → use `checked_sub` / `checked_mul`

5. **Run tests** (unless `$ARGUMENTS` includes `--skip-test`):
   ```bash
   cd "${CARGO_ROOT}"
   cargo test -p <pkg1> -p <pkg2>   # scoped
   cargo test --workspace            # workspace
   ```

6. **If any gate fails**: report lint class and canonical fix, do NOT push.

7. **If all gates pass** and the publication gate above is satisfied:
   ```bash
   git push                         # normal push
   git push -u origin <branch>      # first push (no upstream)
   ```
   If the push is rejected as non-fast-forward, stop and report. Do not retry with a force option.

8. **Report**: pushed branch, commit SHA, scope used, gate results.

## Important

- Never push if fmt or clippy fails.
- `--skip-test` skips the test suite. fmt + clippy always run.
- A local `cargo clippy -p <crate>` pass does NOT guarantee `--workspace --all-targets` passes.
  Use `--all-targets` to match CI behavior.
- After a rebase, re-run at minimum scoped clippy before the branch is published again.
- Never guess package IDs. Resolve them with `/resolve-rust-targets` (`cargo metadata`). Human labels
  are ambiguous: the workspace has both `icn-ledger-app` and `icn-ledger-actor`, which are different
  packages, so a label-to-package table here would be wrong the first time one is renamed.
