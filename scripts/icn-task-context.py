#!/usr/bin/env python3
"""Classify a task and print the SMALLEST context plan that is still safe for it.

    python3 scripts/icn-task-context.py "fix the typo in the README"
    python3 scripts/icn-task-context.py --class rust_impl        # print one class plan
    python3 scripts/icn-task-context.py --list

Deterministic keyword rules, no model call. Two properties matter more than cleverness:
  * AMBIGUITY FAILS TOWARD MORE CONTEXT: when several classes match, the most demanding one wins, and
    a task that matches none is treated as `repository investigation`, never as a trivial lookup.
  * THE SAFETY FLOOR IS CLASS-INDEPENDENT: every plan carries `floor`. A cheap class removes
    discovery work, never a safety rule. `mutation` classes also require preflight (reusable only via
    `icn-evidence.py frame check` returning 0 for the worktree you are in).
Exit 0 always for a classification; 2 for a usage error.
"""
from __future__ import annotations

import argparse
import json
import re
import sys

FLOOR = ["CLAUDE.md invariants and AGENTS.md 'ICN invariants' still apply",
         "no weakening of validation, trust, signature or capability checks",
         "scope is the stated scope; ask before adjacent work",
         "no merge, deploy or live mutation without that action's authorization; AGENTS.md section 9 says what may be published"]
PREFLIGHT = "icn-preflight (skip only if `icn-evidence.py frame check <frame>` exits 0 and the frame names this worktree)"

# order = demand, least to most; ties go to the later entry
CLASSES = {
    "lookup": dict(
        mutation=False, preflight=False, resources="none",
        keywords=r"\b(what is|where is|which file|how many|show me|list|explain|why does|who owns)\b",
        instructions=["CLAUDE.md"], sources=["the file or registry entry asked about"],
        optional=["ops/state/truth/sources.json to find the owner of a fact"], specialists=[],
        verification=["name the file and line you read"], completion="the answer plus the path it came from"),
    "doc_fix": dict(
        mutation=True, preflight=True, resources="none",
        keywords=r"\b(typo|wording|docs?|readme|comment|rename (a )?heading|broken link|documentation)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Scope and mutation discipline"],
        sources=["the owner of the fact being documented (ops/state/truth/sources.json)"],
        optional=["docs/registry.toml when the doc is generated"], specialists=[],
        verification=["python3 docs/scripts/doc_control_check.py", "regenerate derived artifacts if the doc is a projection"],
        completion="diff limited to the named doc plus the checker exit status"),
    "repo_investigation": dict(
        mutation=False, preflight=True, resources="light",
        keywords=r"\b(investigate|audit|how does|trace|architecture|map|inventory|dependency|find all|review the design)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Start from the question, then resolve its owner"],
        sources=["ops/state/truth/sources.json", "scripts/generate-agent-context-spine.py --brief <paths>"],
        optional=["scripts/firewall-taxonomy.toml for crate classes"], specialists=["icn-architect"],
        verification=["cite file:line for every claim", "state what was not examined"],
        completion="findings with paths, plus an explicit list of unexamined areas"),
    "rust_impl": dict(
        mutation=True, preflight=True, resources="heavy",
        keywords=r"\b(implement|add (a )?(function|method|field|crate|test)|refactor|fix (the )?(bug|panic|clippy)|cargo|\.rs\b|rust)\b",
        instructions=["CLAUDE.md", "AGENTS.md: ICN invariants; Verification is path- and claim-specific"],
        sources=["scripts/firewall-taxonomy.toml", "the crate's own tests"],
        optional=[".claude/rules/kernel-boundary.md when touching a kernel crate"], specialists=["icn-rust-core"],
        verification=["cargo fmt --all", "cargo clippy --all-targets", "cargo test -p <affected>", "record each with icn-evidence.py record run"],
        completion="exit statuses bound to the exact HEAD, no zero-test or filtered runs"),
    "governance_authority_impl": dict(
        mutation=True, preflight=True, resources="heavy",
        keywords=r"\b(authority|governance|admission|standing|mandate|quorum|grant|treasury|suspension|custodian|institution)\b",
        instructions=["CLAUDE.md", "AGENTS.md: ICN invariants", "the identity owner in ops/state/truth/sources.json"],
        sources=["ops/state/truth/sources.json (identity and authority owners)", "the relevant ADR"],
        optional=["prior campaign state in the engineering memory"], specialists=["icn-governance-advisor", "icn-identity-iam-advisor"],
        verification=["cargo tests for the owning crate", "an independent review bound to the head", "mutation check of any new guard"],
        completion="tests, a bound independent review, and a statement of which auth/write paths were considered"),
    "ops_investigation": dict(
        mutation=False, preflight=True, resources="light",
        keywords=r"\b(disk|memory pressure|ci (is )?(stalled|red|failing)|runner|deploy(ment)?|service|daemon|logs?|outage|host)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Scope and mutation discipline"],
        sources=["live state (read-only commands)", "ops/state/truth/policy.json for merge policy"],
        optional=["ops/scripts/icn-wait for bounded waiting"], specialists=["icn-ops"],
        verification=["observation commands with exit status", "mark each claim observed / inferred / unknown"],
        completion="observed facts, ranked hypotheses, and what was not checked; no cleanup or restart"),
    "verification_testing": dict(
        mutation=False, preflight=True, resources="heavy",
        keywords=r"\b(verify|run the tests|does it pass|qualif|reproduce|regression|coverage|mutation)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Verification is path- and claim-specific"],
        sources=["the change scope (git diff --stat)"], optional=["ops/state/truth/engineering-leverage.json"],
        specialists=["icn-test-generator"],
        verification=["icn-evidence.py record run for every cited command", "icn-evidence.py record check before reporting (level 2: consistency only; add --expect-digest or --sealed-by for integrity)"],
        completion="records that still describe the current tree"),
    "independent_review": dict(
        mutation=False, preflight=True, resources="light",
        keywords=r"\b(review|second opinion|independent(ly)?|audit the diff|code review|security review)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Verification is path- and claim-specific"],
        sources=["the exact head under review"], optional=["prior review findings"],
        specialists=["icn-code-reviewer", "icn-security-reviewer"],
        verification=["icn-evidence.py review bind --reviewer <not the author>", "re-check after any change"],
        completion="findings bound to a head; stale as soon as the head moves"),
    "publication_prep": dict(
        mutation=True, preflight=True, resources="light",
        keywords=r"\b(push|publish|open (a )?pr|pull request|ship|release|merge|prepare for (review|publication))\b",
        instructions=["CLAUDE.md", "AGENTS.md: Scope and mutation discipline; Completion: publish, then report", "the push / merge-pr skills"],
        sources=["ops/state/truth/policy.json", "live branch protection (read-only)"],
        optional=["icn-evidence.py ci-classify for required-check status"], specialists=["icn-code-reviewer"],
        verification=["full diff and the commits being published read for secrets/identity", "remote head equals local after push",
                      "icn-evidence.py lifecycle: never claim a state the evidence does not support"],
        completion="the authorized action only; merge needs per-PR authorization through icn-merge-pr"),
    "recovery_incident": dict(
        mutation=False, preflight=True, resources="light",
        keywords=r"\b(recover|restore|resume|incident|corrupt|crash(ed)?|interrupted|reboot|lost|wedged)\b",
        instructions=["CLAUDE.md", "AGENTS.md: Scope and mutation discipline"],
        sources=["the latest checkpoint (verify with icn-evidence.py frame check)", "git reflog and worktree list (read-only)"],
        optional=["engineering memory for the campaign"], specialists=["icn-ops"],
        verification=["preserve before repairing: copy evidence first", "state what is known, inferred and unknown"],
        completion="a resumed or rejected checkpoint with the reason, never a silent assumption"),
    "cross_repo": dict(
        mutation=True, preflight=True, resources="light",
        keywords=r"\b(cross[- ]repo|other repo|nycn|mutualware|downstream|multiple repos|several repositories)\b",
        instructions=["CLAUDE.md", "each repo's own AGENTS.md"],
        sources=["ops/state/config/repo-map.json", "each repo's own truth owners"],
        optional=["icn-evidence.py ownership to detect overlapping writers"], specialists=["icn-planner"],
        verification=["one frame per repo/worktree", "no shared Cargo target, index or generated artifact between writers"],
        completion="a per-repo state table; nothing assumed from another repo"),
}


# MUTATION IS NOT DECIDED BY A KEYWORD DENY-LIST ALONE. A keyword list is a list of the verbs somebody thought of:
# "rewrite", "redeploy", "bump", "sync", "pull", "start", "seal" all slipped through the previous one. So the
# default is inverted: a task is read-only ONLY when it is PROVEN so, i.e. every clause opens like a question or
# a read-only request, and no mutating word or write-redirect appears. Anything unproven gets the mutation plan
# (a preflight too many is cheap; a mutation without one is not). The verb list below is the second line of
# defence for tasks that open read-only but hide a verb ("show the branches and delete the stale ones").
# Verbs are matched as whole words with their inflections and an optional re-/un-/de- prefix, so "redeploy",
# "reinstalling" and "deleted" match but "address", "closure", "movie" and "tagline" do not.
_V = (r"delet|remov|drop|destroy|wip|purg|truncat|reset|revert|restart|reboot|terminat|disabl|enabl|bypass|transfer|"
      r"renam|mov|edit|chang|modif|updat|patch|fix|add|implement|refactor|writ|rewrit|creat|commit|merg|push|publish|"
      r"deploy|releas|install|migrat|rotat|clean|prun|forc|overwrit|replac|allow|nuk|unlink|eras|upgrad|downgrad|"
      r"rebas|revok|approv|clos|reopen|squash|amend|grant|deny|flush|rollback|apply|appl|kill|stop|start|bump|sync|"
      r"pull|fetch|configur|generat|build|restor|stash|upload|download|label|seal|cop|set up|tear down|shut down|"
      r"get rid|stage|unstage|checkout|switch|cherry-pick|install|wip|delete|sign off|mark|assign|unassign|merge|"
      r"enroll|register|release|activat|deactivat|provision|scale|resize|mount|unmount|format disk|"
      r"mak|kick|cancel|abort|repair|correct|resolv|finish|complet|land|ship|tidy|prepar|retr|trigger|dispatch|proceed|"
      r"sort it out|sort out|take care of|take care|bring|re-?run|rerun|set|run|execut|launch|spin up|boot|power|wak|flip|toggl|swap|pin|unpin|"
      r"archiv|dismiss|ignor|silenc|mut|ack(?:nowledg)?|snooz|escalat|reassign|rollout|roll out|roll back|promot|demot|rename")
MUTATING = re.compile(
    r"(?<![\w-])(?:re|un|de|pre|over)?-?(?:" + _V + r")(?:e|es|ed|d|ing|s|y|ies|ied|ying|ion|ation|[a-z]ed|[a-z]ing)?(?![\w-])"
    r"|\bget\s+(?:\S+\s+){1,3}?(?:up|running|working|green|passing|back)\b|\bcheck\s+out\b|\bopen\s+(?:a|an|the)\s+(?:pr|pull request|ticket|issue|branch)\b|\b(?:rm|mv|cp|ln|touch|tee|mkfs|chmod|chown|kill)\b|\bsed\s+-\S*i|\bgit\s+(?:stash|add|commit|checkout|switch|clean|gc|"
    r"apply|am|reset|restore|rm|mv|tag|push|pull|fetch|merge|rebase|cherry-pick|config)\b|\brun the migration|\bwrote\b|\bwritten\b",
    re.I)
REDIRECT = re.compile(r"(?<![-=<>\w])>{1,2}\s*[\w./~$]|\|\s*tee\b")
CLAUSE_SPLIT = re.compile(r"\b(?:and|then|also|afterwards|after|before|plus|but|so|otherwise|once|when ready|if)\b|[;&|\n,:]|[.?!]\s", re.I)
READ_OPENER = re.compile(
    r"^\W*(?:please\s+|can you\s+|could you\s+|would you\s+)?(?:what|where|which|who|whom|whose|why|how|when|is|are|was|were|"
    r"does|do (?:we|you|they|i|any|all)|did (?:we|you|they|i|any|all)|explain|show|list|find|search|locate|read|describe|summari[sz]e|compare|"
    r"trace|audit|review|inspect|check(?!\s+out)|look|tell|print|display|identify|count|diff|verify|test|reproduce|qualify|"
    r"investigate|diagnose|debug|analy[sz]e|assess|evaluate|measure|report|give|run the (?:tests?|suite|checks?|lints?|gates?)|"
    r"cat|grep|view|summary|status)\b", re.I)
# NOTE: a bare modal ("can", "could", "should", "would", "will") is NOT an opener: "can you make the tests pass" is a
# request. "can you explain ..." still opens through the optional "can you" prefix followed by a read verb.
CONTINUATION = re.compile(r"^\W*(?:the|a|an|its|their|his|her|this|that|these|those|me|us|them|it|all|each|any|both|which|"
                          r"who|what|where|how|why|when)\b", re.I)

_DET = {"the", "a", "an", "this", "that", "these", "those", "its", "their", "my", "our", "your", "his", "her", "each",
        "every", "any", "all", "of", "recent", "latest", "last", "new", "old", "pending", "open", "stale", "current"}


def has_mutating_verb(task: str) -> bool:
    """A mutating word counts unless it is used as a NOUN: one or two tokens earlier sits a determiner
    ("the build", "the signed commits", "of the release"). "list the changes" is a question; "delete the
    stale ones" and "and deploy it" are not."""
    if len(task) > 1000:      # fail closed instead of scanning (the lookback is quadratic in the match count)
        return True
    for m in MUTATING.finditer(task):
        # look back inside the current clause only: a determiner from the previous sentence says nothing
        clause = re.split(r"[.?!;:,\n]|\b(?:and|then|also|after|before|plus)\b", task[:m.start()].lower())[-1]
        before = re.findall(r"[\w'-]+", clause)[-2:]
        if m.group(0).lower() in {"rm", "mv", "cp", "ln", "touch", "tee", "mkfs", "chmod", "chown", "kill"} or \
                m.group(0).lower().startswith(("git", "sed", "run the migration", "wrote", "written")):
            return True
        if not any(w in _DET for w in before):
            return True
    return False


def read_only_proven(task: str) -> bool:
    """True only when nothing in the task can be read as a state change: no mutating word, no write redirect,
    the first clause opens like a question/read-only request, and every later clause is either one too or a noun
    phrase continuing it (a determiner opens it). Unknown verbs fail this test by design."""
    if has_mutating_verb(task) or REDIRECT.search(task):
        return False
    clauses = [c.strip() for c in CLAUSE_SPLIT.split(task) if c and c.strip(" \t.,?!")]
    if not clauses or not READ_OPENER.match(clauses[0]):
        return False
    for c in clauses[1:]:
        if not (READ_OPENER.match(c) or CONTINUATION.match(c)):
            return False
    return True


def classify(task: str) -> dict:
    hits = [k for k, c in CLASSES.items() if re.search(c["keywords"], task, re.I)]
    order = list(CLASSES)
    mutating_task = has_mutating_verb(task) or bool(REDIRECT.search(task))
    proven = read_only_proven(task)
    if not hits:
        chosen, why = "repo_investigation", "no class matched: defaulting to investigation, never to a trivial lookup"
    else:
        chosen = max(hits, key=order.index)
        why = f"matched {hits}; the most demanding match wins" if len(hits) > 1 else f"matched {hits}"
    c = CLASSES[chosen]
    # fail toward MORE: any matched class that mutates, or a mutating verb, makes the plan a mutation plan
    # a read-only class keeps mutation=False only when the task is PROVEN read-only (see read_only_proven)
    unproven = not proven
    mutation = c["mutation"] or any(CLASSES[h]["mutation"] for h in hits) or mutating_task or unproven
    # a plan keeps what every matched class asks for, the winner's first: one more keyword must never remove context
    ranked = [chosen, *(h for h in hits if h != chosen)]
    merged = {f: list(dict.fromkeys(x for k in ranked for x in CLASSES[k][f]))
              for f in ("instructions", "sources", "optional", "specialists", "verification")}
    verification = merged["verification"]
    if mutation and not c["mutation"]:
        why += ("; a mutating verb, a mutating matched class, or a task not PROVEN read-only (no read-only opening, "
                "or an unrecognised clause) overrides the read-only class: mutation plan")
        verification.append("scope check: icn-evidence.py scope against the authorized paths before and after the change")
    res = plan(chosen, why, hits, mutation, verification, merged["specialists"])
    res.update(instructions=merged["instructions"], required_sources=merged["sources"], optional_retrieval=merged["optional"],
               completion_evidence="; ".join(dict.fromkeys(CLASSES[k]["completion"] for k in ranked)))
    res["resources"] = max((CLASSES[k]["resources"] for k in {chosen, *hits}), key=("none", "light", "heavy").index)    # and the largest build need
    return res


def plan(chosen: str, why: str, hits: list[str], mutation: bool, verification: list[str], specialists: list[str]) -> dict:
    c = CLASSES[chosen]
    return {"class": chosen, "why": why, "all_matches": hits, "mutation": mutation,
            "preflight": PREFLIGHT if c["preflight"] or mutation else "not required (read-only lookup); a mutation would need it",
            "instructions": c["instructions"], "required_sources": c["sources"], "optional_retrieval": c["optional"],
            "specialists": specialists, "verification": verification, "resources": c["resources"],
            "completion_evidence": c["completion"], "floor": FLOOR}


def main(argv):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("task", nargs="*")
    ap.add_argument("--class", dest="cls")
    ap.add_argument("--list", action="store_true")
    a = ap.parse_args(argv)
    if a.list:
        print("\n".join(CLASSES))
        return 0
    if a.cls:
        if a.cls not in CLASSES:
            print(f"unknown class {a.cls!r}; use --list", file=sys.stderr)
            return 2
        c = CLASSES[a.cls]
        res = plan(a.cls, "requested with --class", [a.cls], c["mutation"], c["verification"], c["specialists"])
    elif a.task:
        res = classify(" ".join(a.task))
    else:
        ap.print_usage(sys.stderr)
        return 2
    print(json.dumps(res, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
