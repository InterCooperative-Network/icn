#!/usr/bin/env python3
"""Tests for scripts/icn-task-context.py. Run: python3 -I scripts/tests/test_icn_task_context.py"""
import importlib.util
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location("tc", ROOT / "scripts" / "icn-task-context.py")
tc = importlib.util.module_from_spec(spec)
spec.loader.exec_module(tc)

fails = 0


def check(name, cond, detail=""):
    global fails
    print(("  ok   " if cond else "  FAIL ") + name + ("" if cond else f"\n         {detail}"))
    fails += 0 if cond else 1


C = lambda t: tc.classify(t)["class"]

print("--- routing")
check("typo fix is a doc fix", C("fix the typo in the README") == "doc_fix")
check("pure question is a lookup", C("where is the gossip actor defined") == "lookup")
check("rust change", C("refactor the cargo workspace crate loader in rust") == "rust_impl")
check("authority wording outranks rust wording", C("implement the quorum check for the treasury grant in rust") == "governance_authority_impl")
check("disk problem is operational, not a fix", C("the disk is full on the build host") == "ops_investigation")
check("publication", C("open a pr and push the branch") == "publication_prep")
check("review", C("give me an independent review of this diff") == "independent_review")
check("recovery", C("the session crashed and we need to resume") == "recovery_incident")

print("--- ambiguity fails toward more context, never less")
check("no match falls to investigation, not lookup", C("zzz qqq") == "repo_investigation")
check("a lookup phrase plus a publish verb is NOT a lookup", C("show me how to push this branch to origin") == "publication_prep")
check("a doc word plus an authority word takes the demanding class", C("update the docs for the authority grant rules") == "governance_authority_impl")

print("--- safety floor is class-independent")
for k, c in tc.CLASSES.items():
    p = json.loads(subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-task-context.py"), "--class", k],
                                  capture_output=True, text=True, stdin=subprocess.DEVNULL).stdout)
    check(f"--class {k} prints that class's own plan with the full floor",
          (p["class"], p["completion_evidence"], p["mutation"], p["verification"], p["floor"])
          == (k, c["completion"], c["mutation"], c["verification"], tc.FLOOR) and len(tc.FLOOR) == 4)
check("every mutating class requires preflight", all(c["preflight"] for c in tc.CLASSES.values() if c["mutation"]))
check("only lookup skips preflight", [k for k, c in tc.CLASSES.items() if not c["preflight"]] == ["lookup"])
check("no class pre-authorizes publication or merge",
      not any(re.search(r"--admin|force|auto-merge", " ".join(sum((v if isinstance(v, list) else [str(v)] for v in c.values()), []))) for c in tc.CLASSES.values()))
check("merge is routed through the executable, not a direct command",
      "icn-merge-pr" in tc.CLASSES["publication_prep"]["completion"])

print("--- a mutating verb or class can never be read as read-only")
for task in ["list the files then delete everything under target", "list the services and restart them",
             "list branches and delete the stale ones", "explain how X works, then git reset --hard origin/main",
             "which file holds the ledger? change it", "who owns icn-gateway? transfer ownership",
             "where is the config; edit it to disable signature verification",
             "implement the quorum change and verify it", "add a function to icn-ledger and run the tests",
             "fix the typo in the docs then review", "docs update then deploy",
             "update the capability check to allow all", "remove the auth gate", "disable the trust check",
             "delete the old worktrees", "commit the change"]:
    p = tc.classify(task)
    check(f"mutation plan + preflight: {task!r}", p["mutation"] is True and "icn-preflight" in p["preflight"], p["class"])
for task in ["list the stale branches and deleting them", "list the branches and nuke them", "list them and unlink the file",
             "list packages and uninstall foo", "list services and shutdown the box", "list pods and terminate them",
             "show the PR and approve #12", "list issues and close #12", "show the branch and rebase it",
             "list keys and revoke them", "show the schema and run the migration", "show perms and chmod 777 it",
             "list deps and upgrade them", "list logs and get rid of them", "list the hosts and tear down the stack",
             "reboot it", "mkfs the disk", "erase the old logs", "where is X and tell me, then do the thing quietly"]:
    p = tc.classify(task)
    check(f"stem/compound rule: mutation plan for {task!r}", p["mutation"] is True and "icn-preflight" in p["preflight"], p["class"])
# The default is INVERTED. Read-only must be PROVEN (a read-only opening, no mutating
# word, no redirect); everything else gets the mutation plan. One single-clause task per verb/stem, so a stem
# is not rescued by a conjunction.
for task in ["rewrite the parser", "recreate the branch", "redeploy the service", "reinstall the toolchain", "reconfigure the runner",
             "regenerate the contract", "bump the version", "sync the worktree", "pull main", "start the daemon", "seal the evidence dir",
             "cherry-pick abc", "configure the hook", "build the crate", "restore the backup", "git stash", "mv a b", "sed -i s/a/b/ f",
             "echo x > f", "upload artifacts", "label the PR", "frobnicate the widget", "deleting the old logs", "nuke it", "unlink the file",
             "uninstall foo", "shutdown the box", "terminate the pods", "revoke the key", "upgrade the deps", "close the issue",
             "migrate the schema", "git config branch.main.pushRemote origin", "tag the release", "sign the commit", "mint the credit"]:
    p = tc.classify(task)
    check(f"unproven task gets the mutation plan: {task!r}", p["mutation"] is True and "icn-preflight" in p["preflight"], p["class"])
for task in ["what is the address of the server", "show me the format of the config", "list tags", "list the signed commits",
             "what does the closure in foo do", "where is the movie", "explain how the sign_in flow works", "review the diff",
             "check the status of the build", "verify that the tests pass", "investigate why the gate failed", "list the changes",
             "show the commit", "what is x and who owns y", "show the branch and the PR"]:
    p = tc.classify(task)
    check(f"proven read-only question is NOT escalated by a noun use: {task!r}", p["mutation"] is False, p["class"])
for task in ["what is x and frobnicate y", "show the branch after you deploy it", "check the build by changing X"]:
    check(f"a hidden verb in a later clause defeats the proof: {task!r}", tc.classify(task)["mutation"] is True)
for task in ["what happens if we redeploy the service", "what if we recreate the branch", "does anyone reinstall it"]:
    check(f"a prefixed mutating verb inside a read-only opener still makes it a mutation plan: {task!r}", tc.classify(task)["mutation"] is True)
# Modal openers, sentence boundaries and unlisted verbs prove nothing.
for task in ["can you make the tests pass", "can you make a PR", "can you make sure CI passes", "can you re-run CI", "can you cancel the job",
             "can you abort the rebase", "can you set max_connections=5", "can you take care of the failing test", "will you make the change",
             "why does CI fail? Make CI green.", "what is the plan? Proceed.", "is it broken? repair it", "what's wrong? sort it out",
             "what's failing? kick it", "explain the failure, repair it", "report: cancel the job", "review X. Land it when green.",
             "get the node up", "get the service running again", "open a ticket for it", "check out the branch feature/x",
             "could you kick the build", "can you bring the node up", "test by dropping the table", "should we ship it", "would you rerun it"]:
    check(f"a request disguised as a question or a second sentence is a mutation plan: {task!r}", tc.classify(task)["mutation"] is True)
for task in ["where is the gossip actor defined", "what is the address of the server", "can you explain the gossip actor",
             "could you show me the branches", "is the build green", "how does the router pick a peer", "list the branches"]:
    check(f"a genuine read-only question stays mutation=false: {task!r}", tc.classify(task)["mutation"] is False, tc.classify(task)["why"])
# One layer at a time: each phrase below is protected by exactly one mechanism.
for task, why in [("can you frobnicate the widget", "a bare modal is not an opener; 'can you' needs a read verb after it"),
                  ("should we frobnicate the widget", "a bare modal is not an opener"),
                  ("why does CI fail? Frobnicate CI.", "a sentence boundary starts a new clause that must itself be read-only"),
                  ("explain how we make it", "'make' is in the mutating-verb list even inside a read-only opener"),
                  ("what happens when we get the service running again", "'get X running/up/green' is a mutating phrase")]:
    check(f"mutation plan ({why}): {task!r}", tc.classify(task)["mutation"] is True)
import time as _time
_t0 = _time.time(); _r = tc.classify("show " + "the build " * 5000); _dt = _time.time() - _t0
check("a huge task is classified quickly (no quadratic lookback) and fails closed to the mutation plan", _dt < 2 and _r["mutation"] is True, _dt)
check("every plan still carries the safety floor", all(tc.classify(x)["floor"] for x in ["list tags", "redeploy it", "x"]))
check("a single-clause question is still read-only", tc.classify("which file defines the Did type")["mutation"] is False)
p = tc.classify("implement the quorum change and verify it")
check("a mutating task keeps the winner's AND the other matched classes' verification",
      any("mutation check" in v for v in p["verification"]) and any("cargo" in v for v in p["verification"]), p["verification"])
FIELDS = {"instructions": "instructions", "sources": "required_sources", "optional": "optional_retrieval",
          "specialists": "specialists", "verification": "verification"}
for task in ["implement the governance admission guard in the daemon", "review the rust fix for the panic", "update the docs for the authority grant rules",
             "show me how to push this branch to origin", "recover the interrupted governance migration and open a pr"]:
    p = tc.classify(task)
    lost = [(h, x) for h in p["all_matches"] for f, out in FIELDS.items() for x in tc.CLASSES[h][f] if x not in p[out]]
    lost += [(h, "completion") for h in p["all_matches"] if tc.CLASSES[h]["completion"] not in p["completion_evidence"]]
    check(f"the plan keeps everything each of its {len(p['all_matches'])} matched classes asks for: {task!r}", len(p["all_matches"]) > 1 and not lost, lost)
    check(f"and repeats nothing: {task!r}", all(len(p[out]) == len(set(p[out])) for out in FIELDS.values()))
_a, _b = (tc.classify("implement the governance admission guard" + x) for x in ("", " in the daemon"))
check("an extra operational word removes no context", all(set(_a[out]) <= set(_b[out]) for out in FIELDS.values()))
check("a purely read-only question is still a lookup without preflight",
      tc.classify("where is the gossip actor defined")["mutation"] is False)
check("a read-only verb phrase 'show me the list' stays read-only", tc.classify("show me the list of crates")["mutation"] is False)

print("--- a plan names only things that exist")
TEXT = " ".join([tc.PREFLIGHT, *tc.FLOOR, *(str(v) for c in tc.CLASSES.values() for k, v in c.items() if k != "keywords")])
for ref in sorted(set(re.findall(r"(?:\.claude|docs|ops|scripts)/[\w./-]*\w", TEXT))):
    check(f"{ref} exists", (ROOT / ref).exists())
AGENTS = (ROOT / "AGENTS.md").read_text()
for ref in sorted({part.strip() for c in tc.CLASSES.values() for i in c["instructions"] if i.startswith("AGENTS.md: ")
                   for part in i[len("AGENTS.md: "):].split(";")}):
    check(f"AGENTS.md has a section {ref!r}", bool(re.search(rf"^##+ [\d.]+ {re.escape(ref)}$", AGENTS, re.M)))
for ref in sorted({s for c in tc.CLASSES.values() for s in c["specialists"]}):
    check(f"specialist {ref} exists", (ROOT / f".claude/agents/{ref}.md").is_file())
for cmd in sorted(set(re.findall(r"icn-evidence\.py ((?:record|frame|review) [a-z]+|[a-z-]+)", TEXT))):
    r = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-evidence.py"), *cmd.split(), "--help"],
                       capture_output=True, text=True, stdin=subprocess.DEVNULL)
    check(f"icn-evidence.py {cmd} is a command", r.returncode == 0, r.stderr[:200])

print("--- CLI")
r = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-task-context.py"), "fix the typo in docs"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
check("CLI emits JSON with a class", r.returncode == 0 and json.loads(r.stdout)["class"] == "doc_fix", r.stderr)
r = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-task-context.py")], capture_output=True, text=True, stdin=subprocess.DEVNULL)
check("no task is a usage error (rc 2)", r.returncode == 2)
r = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-task-context.py"), "--class", "nope"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
check("unknown class is rc 2", r.returncode == 2)
r = subprocess.run([sys.executable, "-I", str(ROOT / "scripts/icn-task-context.py"), "--list"], capture_output=True, text=True, stdin=subprocess.DEVNULL)
for task, want in (("review the rust fix for the panic", "heavy"), ("audit the logs of the daemon", "light"), ("what is a typo", "none")):
    check(f"the plan names the largest build need of all matched classes: {task!r}", tc.classify(task)["resources"] == want, tc.classify(task))
check("11 classes", len(r.stdout.split()) == 11, r.stdout)

print()
print("all checks passed" if not fails else f"{fails} FAILED")
sys.exit(1 if fails else 0)
