#!/usr/bin/env bash
# what-matters-now.sh — Live operational truth synthesis for ICN
#
# Answers: "What is true right now?" for agents and humans alike.
# All output is derived from live sources — no hardcoded state.
#
# Usage:
#   bash ops/scripts/what-matters-now.sh          # human-readable
#   bash ops/scripts/what-matters-now.sh --json   # machine-readable JSON
#   bash ops/scripts/what-matters-now.sh --drift  # drift check only (exit 1 on drift)
#
# This script is the canonical preflight for ICN agent sessions.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

MODE="${1:-human}"
# Counted with an assignment, never `((DRIFT_ERRORS++))`. Under `set -e` an
# arithmetic *command* whose value is zero exits 1, and post-increment evaluates to
# the value before the increment -- so the very first drift (0 -> 1) aborted this
# script and the report below became unreachable exactly when it had something to
# say (icn#2723).
DRIFT_ERRORS=0

# ─── helpers ────────────────────────────────────────────────────────────────

json_escape() { python3 -c "import sys,json; print(json.dumps(sys.stdin.read().strip()))" 2>/dev/null || cat; }

check_file() {
  local f="$1"
  if [[ ! -f "${REPO_ROOT}/${f}" ]]; then
    echo "MISSING: ${f}" >&2
    DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
    return 1
  fi
  return 0
}

section() { echo ""; echo "── $* ──"; }

# ─── Phase 1: canonical file existence ──────────────────────────────────────

TRUTH_FILES=(
  "ops/state/truth/sources.json"
  "ops/state/truth/policy.json"
  "ops/state/truth/agents.json"
  "ops/state/truth/skills.json"
  "ops/state/config/repo-map.json"
  "ops/state/sprint/current.json"
)

TRUTH_OK=true
MISSING_TRUTH_FILES=""
for f in "${TRUTH_FILES[@]}"; do
  if [[ ! -f "${REPO_ROOT}/${f}" ]]; then
    TRUTH_OK=false
    # Record which one. This loop previously counted silently, so the report
    # below could say only "Missing canonical truth files" and an operator was
    # left to find the gap by hand (icn#2723).
    MISSING_TRUTH_FILES="${MISSING_TRUTH_FILES}    ${f}"$'\n'
    DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
  fi
done

# ─── Phase 2: symlink verification ──────────────────────────────────────────
# PROJECT_SKILLS is the project-level .claude/skills (outside the repo checkout).
# It only exists on developer machines, not in CI. Skip when absent.

PROJECT_SKILLS="${REPO_ROOT}/../.claude/skills"
SYMLINK_SKILLS=("status" "sync-and-build" "worktree")
SYMLINKS_OK=true
SYMLINK_WARNINGS=""
SYMLINK_NOTES=""

if [[ -d "${PROJECT_SKILLS}" ]]; then
  for skill in "${SYMLINK_SKILLS[@]}"; do
    link="${PROJECT_SKILLS}/${skill}"
    if [[ -L "${link}" ]]; then
      resolved="$(readlink -f "${link}" 2>/dev/null || echo "BROKEN")"
      canonical="${REPO_ROOT}/ops/automation/skills/${skill}"
      if [[ "${resolved}" == "${canonical}" ]]; then
        :
      elif [[ -f "${resolved}/SKILL.md" && "${resolved}" == */ops/automation/skills/"${skill}" ]]; then
        # PROJECT_SKILLS is the parent directory shared by every worktree of this repository, so
        # its links can name only one checkout. A link to another checkout's real skill is machine
        # state, not drift in THIS tree (drift-check.sh reports the same condition as a warning).
        # Without this, drift mode failed in every worktree except the one the links name, and a
        # gate that always fails is a gate agents learn to discard with `|| true`.
        SYMLINK_NOTES+="  NOTE: .claude/skills/${skill} → ${resolved} (another checkout of this repository)"$'\n'
      else
        SYMLINKS_OK=false
        SYMLINK_WARNINGS+="  WRONG TARGET: .claude/skills/${skill} → ${resolved}"$'\n'
        DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
      fi
    elif [[ -d "${link}" ]]; then
      SYMLINKS_OK=false
      SYMLINK_WARNINGS+="  NOT SYMLINK: .claude/skills/${skill} is a plain directory (run ops/scripts/setup-skill-symlinks.sh)"$'\n'
      DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
    else
      SYMLINKS_OK=false
      SYMLINK_WARNINGS+="  MISSING: .claude/skills/${skill} (run ops/scripts/setup-skill-symlinks.sh)"$'\n'
      DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
    fi
  done
fi

# ─── Phase 3: stale path detection ──────────────────────────────────────────

STALE_PATTERNS=(
  "icn-ops/state"
  "sync-from-icn.sh"
  "10\.8\.10\.4[012]"
)

STALE_FILES=(
  "ops/automation/skills"
  ".claude/agents"
  ".claude/skills"
  "ops/CLAUDE.md"
)

STALE_HITS=""
for pattern in "${STALE_PATTERNS[@]}"; do
  for dir in "${STALE_FILES[@]}"; do
    full_dir="${REPO_ROOT}/${dir}"
    if [[ -e "${full_dir}" ]]; then
      hits=$(grep -rn "${pattern}" "${full_dir}" 2>/dev/null | grep -v ".pyc" | grep -v "Binary" || true)
      if [[ -n "${hits}" ]]; then
        STALE_HITS+="  [${pattern}] in ${dir}:"$'\n'
        while IFS= read -r line; do
          STALE_HITS+="    ${line}"$'\n'
        done <<< "${hits}"
        DRIFT_ERRORS=$(( DRIFT_ERRORS + 1 ))
      fi
    fi
  done
done

# ─── Phase 4: live git state ─────────────────────────────────────────────────

BRANCH=$(git -C "${REPO_ROOT}" branch --show-current 2>/dev/null || true)
if [[ -z "${BRANCH}" ]]; then
  # A detached HEAD is not an error: `git branch --show-current` exits 0 and prints
  # nothing, so the `|| echo "unknown"` fallback this replaces could never fire. CI
  # checks out detached on pull_request, so --json shipped "branch": "" to every
  # consumer and the human mode printed a bare "Branch:". Found by the --json runner
  # added for icn#2638 -- the mode had no consumer to notice before.
  BRANCH="detached at $(git -C "${REPO_ROOT}" rev-parse --short HEAD 2>/dev/null || echo "unknown")"
fi
DIRTY=$(git -C "${REPO_ROOT}" status --porcelain 2>/dev/null | wc -l | tr -d ' ')
DIRTY_STATUS=$([[ "${DIRTY}" == "0" ]] && echo "clean" || echo "${DIRTY} uncommitted change(s)")

WORKTREES=$(git -C "${REPO_ROOT}" worktree list 2>/dev/null | awk '{print $1, $3}' || echo "unavailable")

# ─── Phase 5: sprint state ──────────────────────────────────────────────────

# sprint_state owns the CADENCE (is a sprint running), never "what is being worked
# on now" — that is a live issue/PR query (Refs icn#2634). A dormant cadence is a
# truthful answer and must be reported as such, not as a stale sprint number.
SPRINT_FILE="${REPO_ROOT}/ops/state/sprint/current.json"
# The sprint file path is passed as sys.argv, never spliced into the Python
# source. A checkout path can legally contain a single quote; splicing it into a
# string literal closed the literal and parsed the rest as Python, so the lookup
# silently fell back and misreported a readable file as unreadable -- the same
# class icn#2638/#2688 removed from the --json payload, on this path (icn#2722).
# This mirrors the canonical safe form in ops/scripts/drift-check.sh.
SPRINT_SUMMARY=$(python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
if d.get('cadence') == 'dormant' or d.get('active_sprint') is None:
    print('no active sprint (cadence dormant)')
else:
    print('Sprint %s (%s)' % (d.get('active_sprint'), d.get('status','?')))
" "${SPRINT_FILE}" 2>/dev/null || echo "unresolved (sprint owner unreadable)")
# Emitted as JSON, not as Python source. The --json payload consumes this with json.loads;
# repr() was only ever correct because the payload used to be built by splicing shell values
# into Python source, which is the defect icn#2638 names.
SPRINT_ACTIVE_JSON=$(python3 -c "import json,sys; d=json.load(open(sys.argv[1])); v=d.get('active_sprint'); print(json.dumps(v if isinstance(v,(int,type(None))) else str(v)))" "${SPRINT_FILE}" 2>/dev/null || echo "null")
SPRINT_STATUS=$(python3 -c "import json,sys; d=json.load(open(sys.argv[1])); print(d.get('status','?'))" "${SPRINT_FILE}" 2>/dev/null || echo "?")
SPRINT_TASKS=$(python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
tasks = d.get('tasks', [])
from collections import Counter
counts = Counter(t.get('status','unknown') for t in tasks)
print(', '.join(f'{v} {k}' for k,v in sorted(counts.items())) or 'none')
" "${SPRINT_FILE}" 2>/dev/null || echo "unavailable")

# ─── Phase 6: open PRs (if gh available) ────────────────────────────────────

PR_STATE="unavailable (gh not authenticated or offline)"
if command -v gh &>/dev/null && gh auth status &>/dev/null 2>&1; then
  PR_COUNT=$(gh pr list --repo InterCooperative-Network/icn --json number 2>/dev/null | python3 -c "import sys,json; print(len(json.load(sys.stdin)))" 2>/dev/null || echo "?")
  if [[ "${PR_COUNT}" == "0" ]]; then
    PR_STATE="none open"
  elif [[ "${PR_COUNT}" =~ ^[0-9]+$ ]]; then
    PR_STATE="${PR_COUNT} open"
    PR_LIST=$(gh pr list --repo InterCooperative-Network/icn --json number,title --jq '.[] | "  #\(.number) \(.title)"' 2>/dev/null || echo "  (details unavailable)")
  fi
fi

# ─── Phase 7: canonical paths ────────────────────────────────────────────────

# Path via sys.argv, not spliced into the source -- same reason as the sprint
# lookups above (icn#2722). ${REPO_ROOT} is the checkout path and can contain a
# single quote.
POLICY_CHECKS=$(python3 -c "
import json, sys
d = json.load(open(sys.argv[1]))
checks = d['merge']['required_checks']
print(str(len(checks)) + ' required checks')
" "${REPO_ROOT}/ops/state/truth/policy.json" 2>/dev/null || echo "?")

# ─── Output ──────────────────────────────────────────────────────────────────

if [[ "${MODE}" == "--json" ]]; then
  # Values reach Python as ENVIRONMENT, never as interpolated Python source (Refs icn#2638).
  # The previous form spliced shell values into the heredoc body, so every field had to be
  # valid *Python source*: the shell booleans below arrived as the bare names `true`/`false`
  # and the mode died with NameError before json.dumps ever ran. Passing by environment
  # removes the entire class of defect -- a value can no longer be syntax.
  WMN_REPO_ROOT="${REPO_ROOT}" \
  WMN_BRANCH="${BRANCH}" \
  WMN_DIRTY_STATUS="${DIRTY_STATUS}" \
  WMN_SPRINT_SUMMARY="${SPRINT_SUMMARY}" \
  WMN_SPRINT_ACTIVE_JSON="${SPRINT_ACTIVE_JSON}" \
  WMN_SPRINT_STATUS="${SPRINT_STATUS}" \
  WMN_SPRINT_TASKS="${SPRINT_TASKS}" \
  WMN_PR_STATE="${PR_STATE}" \
  WMN_POLICY_CHECKS="${POLICY_CHECKS}" \
  WMN_DRIFT_ERRORS="${DRIFT_ERRORS}" \
  WMN_TRUTH_OK="${TRUTH_OK}" \
  WMN_SYMLINKS_OK="${SYMLINKS_OK}" \
  python3 - <<'PY_JSON_EOF'
import json, os


def env(name):
    return os.environ.get(name, "")


def flag(name):
    """The shell sets these to the literal strings "true"/"false"."""
    return env(name) == "true"


repo_root = env("WMN_REPO_ROOT")

# active_sprint is genuinely nullable: a dormant cadence is a truthful answer, not a gap.
try:
    sprint_active = json.loads(env("WMN_SPRINT_ACTIVE_JSON"))
except ValueError:
    sprint_active = None

data = {
    "repo_root": repo_root,
    "workspace_root": repo_root + "/icn",
    "branch": env("WMN_BRANCH"),
    "working_tree": env("WMN_DIRTY_STATUS"),
    "sprint": {
        "summary": env("WMN_SPRINT_SUMMARY"),
        "active_sprint": sprint_active,
        "status": env("WMN_SPRINT_STATUS"),
        "tasks": env("WMN_SPRINT_TASKS"),
    },
    "current_work_owner": (
        "live issue/PR query \u2014 see live_issue_state / live_pr_state "
        "in ops/state/truth/sources.json"
    ),
    "open_prs": env("WMN_PR_STATE"),
    "merge_policy": env("WMN_POLICY_CHECKS") + " (read ops/state/truth/policy.json)",
    "drift_errors": int(env("WMN_DRIFT_ERRORS") or 0),
    "truth_files_ok": flag("WMN_TRUTH_OK"),
    "symlinks_ok": flag("WMN_SYMLINKS_OK"),
    "canonical_truth": "ops/state/truth/sources.json",
    "canonical_policy": "ops/state/truth/policy.json",
    "canonical_agents": "ops/state/truth/agents.json",
    "canonical_skills": "ops/state/truth/skills.json",
}
print(json.dumps(data, indent=2))
PY_JSON_EOF
  exit ${DRIFT_ERRORS}
fi

if [[ "${MODE}" == "--drift" ]]; then
  if [[ ${DRIFT_ERRORS} -gt 0 ]]; then
    echo "DRIFT DETECTED: ${DRIFT_ERRORS} problem(s)"
    if [[ "${TRUTH_OK}" == "false" ]]; then
      echo "  Missing canonical truth files:"
      printf '%s' "${MISSING_TRUTH_FILES}"
    fi
    [[ "${SYMLINKS_OK}" == "false" ]] && printf '%s' "${SYMLINK_WARNINGS}"
    [[ -n "${STALE_HITS}" ]] && printf 'Stale paths:\n%s' "${STALE_HITS}"
    exit 1
  fi
  [[ -n "${SYMLINK_NOTES}" ]] && printf '%s' "${SYMLINK_NOTES}"
  echo "OK: no drift detected"
  exit 0
fi

# ─── Human-readable output ───────────────────────────────────────────────────

echo "╔══════════════════════════════════════════════════════╗"
echo "║          ICN — What Matters Now                      ║"
echo "╚══════════════════════════════════════════════════════╝"

section "Repo"
echo "  Root:      ${REPO_ROOT}"
echo "  Workspace: ${REPO_ROOT}/icn  (cargo commands run from here)"
echo "  Branch:    ${BRANCH}"
echo "  State:     ${DIRTY_STATUS}"

section "Worktrees"
while IFS= read -r line; do
  echo "  ${line}"
done <<< "${WORKTREES}"

section "Sprint cadence"
echo "  ${SPRINT_SUMMARY}"
echo "  Tasks on board: ${SPRINT_TASKS}"
echo "  Cadence record: ops/state/sprint/current.json"
echo "  Current work is NOT here — query live issues/PRs (live_issue_state, live_pr_state)"

section "Open PRs"
echo "  ${PR_STATE}"
if [[ -n "${PR_LIST:-}" ]]; then
  echo "${PR_LIST}"
fi

section "Merge Policy"
echo "  ${POLICY_CHECKS}  (squash-by-default, admin bypass for queue-stalled only)"
echo "  Source: ops/state/truth/policy.json"

section "Canonical Truth Files"
if [[ "${TRUTH_OK}" == "true" ]]; then
  echo "  ✓ All present (sources.json, policy.json, agents.json, skills.json)"
else
  echo "  ✗ Some canonical files missing — run from repo root"
fi

section "Skill Symlinks"
if [[ "${SYMLINKS_OK}" == "true" ]]; then
  echo "  ✓ status, sync-and-build, worktree → ops/automation/skills/"
else
  printf '  ✗ Problems:\n%s' "${SYMLINK_WARNINGS}"
  echo "  Fix: bash ops/scripts/setup-skill-symlinks.sh"
fi

section "Drift Check"
if [[ ${DRIFT_ERRORS} -eq 0 ]]; then
  echo "  ✓ No stale paths detected"
elif [[ -n "${STALE_HITS}" ]]; then
  printf '  ✗ Stale path hits:\n%s' "${STALE_HITS}"
fi

echo ""
echo "Drift errors: ${DRIFT_ERRORS}"
if [[ ${DRIFT_ERRORS} -gt 0 ]]; then
  exit 1
fi
