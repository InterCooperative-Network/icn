#!/usr/bin/env python3
"""Tests for scripts/icn-evidence.py (frame, record, ci-classify).

Every case runs the tool as a subprocess against a disposable git repository and asserts on the exit
status AND the stated reason. Nothing touches the network or the real checkout.

"scenario X" in a case name is a stable label for the failure situation the case reproduces.

    python3 scripts/tests/test_icn_evidence.py
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import types
from pathlib import Path

TOOL = Path(__file__).resolve().parents[1] / "icn-evidence.py"
FAIL: list[str] = []


def check(desc: str, cond: bool, detail: str = "") -> None:
    print(("  ok   " if cond else "  FAIL ") + desc + ("" if cond else f" :: {str(detail)[:300]}"))
    if not cond:
        FAIL.append(desc)


def sh(cwd: Path, *args: str) -> str:
    return subprocess.run(["git", "-c", "user.email=t@t", "-c", "user.name=t", *args], cwd=cwd,
                          check=True, capture_output=True, text=True).stdout


def repo(td: str) -> Path:
    r = Path(td) / "repo"
    r.mkdir()
    sh(r, "init", "-q", "-b", "main", ".")
    (r / "a.txt").write_text("one\n")
    sh(r, "add", "-A")
    sh(r, "commit", "-q", "-m", "init")
    return r


def tool(*args: str, cwd: Path | None = None, env: dict | None = None) -> tuple[int, str]:
    p = subprocess.run([sys.executable, "-I", str(TOOL), *args], cwd=cwd, capture_output=True,
                       text=True, env=env)
    return p.returncode, p.stdout + p.stderr


def snapshot(r: Path, out: Path, **kw) -> None:
    args = ["frame", "snapshot", "--repo", str(r), "--out", str(out)]
    for k, v in kw.items():
        args += [f"--{k.replace('_', '-')}", v]
    rc, o = tool(*args)
    assert rc == 0, o


print("--- frame: a checkpoint is a claim about a moment; check says whether it passed ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    f = Path(td) / "frame.json"
    snapshot(r, f, authorization="operator: local work only", campaign="t")
    rc, out = tool("frame", "check", str(f))
    check("an unchanged tree is VALID (rc 0)", rc == 0 and "VALID" in out, out)
    check("authorization is never reported as verifiable", "not machine-verifiable" in out, out)
    fr = json.loads(f.read_text())
    check("the authorization text is recorded with a hash", fr["authorization"]["sha256"] and
          fr["authorization"]["machine_verifiable"] is False)

    (r / "a.txt").write_text("two\n")
    rc, out = tool("frame", "check", str(f))
    check("an edited tracked file is STALE (rc 3)", rc == 3 and "working tree differs" in out, out)
    sh(r, "checkout", "--", "a.txt")
    rc, out = tool("frame", "check", str(f))
    check("reverting the edit makes the frame VALID again", rc == 0, out)

    (r / "new.txt").write_text("x\n")
    rc, out = tool("frame", "check", str(f))
    check("a new untracked file is STALE", rc == 3 and "working tree differs" in out, out)
    (r / "new.txt").unlink()

    (r / "b.txt").write_text("b\n")
    sh(r, "add", "-A")
    sh(r, "commit", "-q", "-m", "second")
    rc, out = tool("frame", "check", str(f))
    check("a new commit is STALE and names the HEAD change", rc == 3 and "HEAD" in out, out)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "scratch.rs").write_text("version one\n")          # untracked at snapshot time
    f = Path(td) / "frame.json"
    snapshot(r, f)
    rc, out = tool("frame", "check", str(f))
    check("a tree that was already dirty (untracked file) is VALID while unchanged", rc == 0, out)
    (r / "scratch.rs").write_text("version two\n")          # same path, different content
    rc, out = tool("frame", "check", str(f))
    check("changing the CONTENT of an already-untracked file is STALE (same path, same count)",
          rc == 3 and "working tree differs" in out, out)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    f = Path(td) / "frame.json"
    snapshot(r, f)
    fr = json.loads(f.read_text())
    fr["host"] = "some-other-host"
    f.write_text(json.dumps(fr))
    rc, out = tool("frame", "check", str(f))
    check("a frame from another host is WRONG_HOST (rc 4), not silently valid",
          rc == 4 and "WRONG_HOST" in out, out)

    fr["host"] = os.uname().nodename
    fr["worktree"] = str(Path(td) / "gone")
    f.write_text(json.dumps(fr))
    rc, out = tool("frame", "check", str(f))
    check("a frame whose worktree vanished is STALE", rc == 3 and "no longer exists" in out, out)

    fr["worktree"] = str(r)
    fr["created_at"] = "2020-01-01T00:00:00Z"
    f.write_text(json.dumps(fr))
    rc, out = tool("frame", "check", str(f), "--max-age", "3600")
    check("an old frame is STALE by age even if the tree is unchanged", rc == 3 and "old" in out, out)

    f.write_text("{not json")
    rc, out = tool("frame", "check", str(f))
    check("an unreadable frame is an error (rc 2), never VALID", rc == 2, out)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    sh(r, "checkout", "-q", "-b", "local-only")
    sh(r, "config", "branch.local-only.pushRemote", "DO-NOT-PUSH-local-only")
    f = Path(td) / "frame.json"
    snapshot(r, f)
    check("a push-guarded branch is recorded as local_only",
          json.loads(f.read_text())["publication"]["local_only"] is True)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    f = Path(td) / "frame.json"
    snapshot(r, f)
    # a process whose argv[0] is `cargo`, running in the worktree, that the frame did not know about
    proc = subprocess.Popen(["bash", "-c", "exec -a cargo sleep 30"], cwd=r)
    try:
        time.sleep(0.3)
        rc, out = tool("frame", "check", str(f))
        check("a build started in the worktree after the frame makes it STALE",
              rc == 3 and "build running" in out, out)
    finally:
        proc.terminate()
        proc.wait()

print()
print("--- record: the exit status survives, and a vacuous or moving run is not verification ---")
FAKE_VACUOUS = ("print('running 0 tests'); print(); "
                "print('test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')")
FAKE_FILTERED = ("print('running 0 tests'); print(); "
                 "print('test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 12 filtered out')")
FAKE_GOOD = ("print('running 3 tests'); print(); "
             "print('test result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out')")
FAKE_FAILED_RC0 = ("print('running 2 tests'); print(); "
                   "print('test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out')")


def run_record(r: Path, out: Path, *cmd: str) -> tuple[int, str, dict | None]:
    rc, o = tool("record", "run", "--task", "t1", "--out", str(out), "--cwd", str(r), "--", *cmd)
    recs = sorted(out.glob("t1.*.json"))
    return rc, o, (json.loads(recs[-1].read_text()) if recs else None)


# The words of the command say nothing here: a wrapper script, or a test binary started directly.
LIBTEST = "test result: ok. {} passed; 0 failed; {} ignored; 0 measured; {} filtered out; finished in 0.00s"
for what, summary, good in (
        ("every libtest test ignored", LIBTEST.format(0, 1, 0), False),
        ("every libtest test filtered out", LIBTEST.format(0, 0, 7), False),
        ("an empty libtest suite", LIBTEST.format(0, 0, 0), False),
        ("every pytest test skipped", "===== 2 skipped in 0.01s =====", False),
        ("no nextest test run", "     Summary [   0.001s] 0 tests run: 0 passed, 4 skipped", False),
        ("one libtest test that passed", LIBTEST.format(1, 1, 0), True),
        ("no test summary at all", "built 3 crates", True)):
    with tempfile.TemporaryDirectory() as td:
        r, out = repo(td), Path(td) / "ev"
        suite = Path(td) / "suite"
        suite.write_text(f"#!/bin/sh\necho '{summary}'\n")
        suite.chmod(0o755)
        for how, cmd in (("directly", [str(suite)]), ("through sh -c", ["sh", "-c", str(suite)])):
            rc, o, rec = run_record(r, out, *cmd)
            vac = any(x.startswith("vacuous") for x in rec["flags"])
            check(f"{what}, run {how}: {'accepted' if good else 'rejected as vacuous (rc 5)'}",
                  (rc == 0 and rec["accepted"]) if good else (rc == 5 and vac and not rec["accepted"]), o)
            rc, o = tool("record", "check", str(sorted(out.glob("t1.*.json"))[-1]))
            check(f"{what}, run {how}: record check {'agrees' if good else 'does not call it valid'}", (rc == 0) == good, o)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    out = Path(td) / "ev"
    rc, o, rec = run_record(r, out, sys.executable, "-c", FAKE_GOOD, "test")
    check("a passing test run is ACCEPTED with counts parsed",
          rc == 0 and rec["accepted"] and rec["tests"]["passed"] == 3 and rec["tests"]["ignored"] == 1, o)
    check("the record binds the commit and the tree", rec["commit"] == sh(r, "rev-parse", "HEAD").strip()
          and rec["tree_before"]["tree_sha256"] == "clean")

    rc, o, rec = run_record(r, out, sys.executable, "-c", "import sys; sys.exit(7)")
    check("a failing command's own exit status is returned (7), not flattened", rc == 7, o)
    check("...and the record says NOT accepted", rec["accepted"] is False and rec["exit_status"] == 7)

    rc, o, rec = run_record(r, out, sys.executable, "-c", FAKE_VACUOUS, "test")
    check("a test command that ran no tests is rejected as vacuous (rc 5)",
          rc == 5 and any("vacuous" in x for x in rec["flags"]), o)

    rc, o, rec = run_record(r, out, sys.executable, "-c", FAKE_FILTERED, "test")
    check("a run where every test was filtered out is rejected",
          rc == 5 and any("filtered" in x for x in rec["flags"]), o)

    rc, o, rec = run_record(r, out, sys.executable, "-c", FAKE_FAILED_RC0, "test")
    check("a FAILED suite behind an exit 0 is flagged as inconsistent",
          rc == 5 and any("inconsistent" in x for x in rec["flags"]), o)

    rc, o, rec = run_record(r, out, "sh", "-c", "sh -c 'exit 3' | tail -1")
    check("a shell pipeline without pipefail is flagged (the status it returns may be a mask)",
          rc == 5 and any("pipefail" in x for x in rec["flags"]), o)
    rc, o, rec = run_record(r, out, "bash", "-c", "set -o pipefail; bash -c 'exit 3' | tail -1")
    check("...and with pipefail the real failure comes through (rc 3)", rc == 3, o)

    rc, o, rec = run_record(r, out, sys.executable, "-c",
                            f"open({str(r / 'a.txt')!r}, 'w').write('changed during the run')")
    check("a run that edits the source tree under test is rejected",
          rc == 5 and any("source changed" in x for x in rec["flags"]), o)
    sh(r, "checkout", "--", "a.txt")

print()
for label, line, want in (
        ("only ignored tests", "running 1 test\\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out", 5),
        ("a passing pytest run", "==== 2 passed, 1 skipped in 0.03s ====", 0),
        ("a quiet passing pytest run", "1 passed in 0.01s", 0),
        ("a pytest run that only skipped", "=== 3 skipped in 0.02s ===", 5),
        ("a pytest run that only xfailed (run=False reports the same word)", "=== 1 xfailed in 0.02s ===", 5),
        ("a pytest run with an xfail beside a pass", "=== 1 passed, 1 xfailed in 0.02s ===", 0),
        ("a pytest run that collected nothing", "=== no tests ran in 0.01s ===", 5),
        ("a failing pytest summary behind exit 0", "=== 1 failed, 2 passed in 0.10s ===", 5),
        ("a passing nextest run", "     Summary [   0.512s] 3 tests run: 3 passed (1 slow), 4 skipped", 0),
        ("a failing nextest summary behind exit 0", "     Summary [   0.5s] 3 tests run: 2 passed, 1 failed, 0 skipped", 5),
        ("output with no summary this tool knows", "everything is fine", 5)):
    with tempfile.TemporaryDirectory() as td:
        r = repo(td)
        # `printf` ignores the extra words; they only make the command look like a test runner
        rc, o = tool("record", "run", "--task", "t", "--out", str(Path(td) / "ev"), "--cwd", str(r), "--", "printf", line + "\\n", "pytest")
        check(f"record run: {label} -> rc {want}", rc == want, o)
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "verify.sh").write_text("#!/bin/sh\nexit 0\n")
    (r / "verify.sh").chmod(0o755)
    tool("record", "run", "--task", "x", "--out", str(Path(td) / "ev"), "--cwd", str(r), "--", "./verify.sh")
    rj = str(Path(td) / "ev/x.1.json")
    rc, o = tool("record", "check", rj)
    check("a record of an untracked script is valid while nothing changes", rc == 0, o)
    (r / "verify.sh").chmod(0o644)
    rc, o = tool("record", "check", rj)
    check("removing an untracked script's executable bit makes the record STALE", rc == 3, o)
print("--- record check: a stored result describes one tree, no other ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    tool("record", "run", "--task", "rel", "--out", "ev", "--cwd", str(r), "--", "true", cwd=Path(td))
    rc, o = tool("record", "check", str(Path(td) / "ev/rel.1.json"), cwd=Path("/"))
    check("a record written with a relative --out can be checked from another directory", rc == 0 and "VALID" in o, o)
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    out = Path(td) / "ev"
    rc, o, rec = run_record(r, out, sys.executable, "-c", FAKE_GOOD, "test")
    recfile = sorted(out.glob("t1.*.json"))[-1]
    rc, o = tool("record", "check", str(recfile))
    check("an untouched tree: VALID", rc == 0 and "VALID" in o, o)
    (r / "a.txt").write_text("edited after the run\n")
    rc, o = tool("record", "check", str(recfile))
    check("an edit after the run: STALE (rc 3)", rc == 3 and "no longer the one" in o, o)
    sh(r, "checkout", "--", "a.txt")
    Path(rec["log"]["path"]).write_text("tampered\n")
    rc, o = tool("record", "check", str(recfile))
    check("a modified evidence log: STALE", rc == 3 and "modified" in o, o)
    Path(rec["log"]["path"]).unlink()
    rc, o = tool("record", "check", str(recfile))
    check("a missing evidence log: STALE", rc == 3 and "missing" in o, o)

print()
print("--- ci-classify: status for a report, never a merge verdict ---")


def ci(doc: dict) -> tuple[int, dict]:
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "ci.json"
        p.write_text(json.dumps(doc))
        rc, o = tool("ci-classify", str(p))
        return rc, json.loads(o)


def chk(name, bucket, head="a" * 40):
    d = {"name": name, "bucket": bucket, "state": bucket.upper(), "workflow": "ci"}
    if head:
        d["head_sha"] = head
    return d


base = {"default_branch": "main", "base": "main", "pr_head_sha": "a" * 40}
rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "pass"), chk("test", "pass")]})
check("every required check passing on the head: PASS_ALL (rc 0)", rc == 0 and d["verdict"] == "PASS_ALL")
check("...and it says it is not a merge verdict", "icn-merge-pr" in d["not_a_merge_verdict"])

rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "pass"), chk("test", "pending")]})
check("scenario B: a queued required check is PENDING (rc 10), not a pass and not a bypass cue",
      rc == 10 and d["verdict"] == "PENDING" and "admin" not in json.dumps(d).lower())

rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "pass"), chk("test", "skipping")]})
check("scenario D: a skipped required check is NOT_QUALIFIED (rc 11), never PASS_ALL",
      rc == 11 and d["verdict"] == "NOT_QUALIFIED")

rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "pass"), chk("test", "cancel")]})
check("a cancelled required check is NOT_QUALIFIED", rc == 11)

rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass"), chk("rust-test", "skipping")],
            "claim_requires": ["rust-test"]})
check("scenario D: 'Rust was tested' is unsupported when the Rust job was skipped",
      rc == 11 and any("claim not supported" in n for n in d["notes"]))

for label, rust in (("for another head", [chk("rust-test", "pass", head="b" * 40)]),
                    ("not bound to a head", [chk("rust-test", "pass", head=None)]),
                    ("listed after a failure", [chk("rust-test", "fail"), chk("rust-test", "pass")])):
    rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass"), *rust], "claim_requires": ["rust-test"]})
    check(f"a claim is not supported by a pass {label}", rc == 11 and any("claim not supported" in n for n in d["notes"]), d)
for first, second in ((chk("fmt", "pass"), chk("fmt", "pass", head="b" * 40)), (chk("fmt", "pass", head="b" * 40), chk("fmt", "pass"))):
    rc, d = ci({**base, "required": ["fmt"], "checks": [first, second]})
    check("a required pass for another head is STALE_HEAD whatever the input order", rc == 12, d)
rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass"), chk("fmt", "pass", head=None)]})
check("an unbound second pass is not hidden by a bound first one", rc == 15, d)
rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass"), chk("rust-test", "pass")], "claim_requires": ["rust-test"]})
check("a claim IS supported by a pass bound to this head", rc == 0 and d["verdict"] == "PASS_ALL", d)

rc, d = ci({"default_branch": "main", "base": "feature/stack-base", "pr_head_sha": "a" * 40,
            "required": [], "checks": [chk("fmt", "pass"), chk("test", "pass")]})
check("scenario C: an empty required set on a stacked PR is UNKNOWN (rc 14), not green",
      rc == 14 and d["verdict"] == "UNKNOWN" and any("default branch" in n for n in d["notes"]))

rc, d = ci({**base, "required": None, "checks": [chk("fmt", "pass")]})
check("a required set that could not be resolved is UNKNOWN", rc == 14)

rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "pass")]})
check("a required check that never reported is PENDING, listed as MISSING",
      rc == 10 and any(r["result"] == "MISSING" for r in d["rows"]))

rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass", head="b" * 40)]})
check("scenario E: a pass recorded for another head is STALE_HEAD (rc 12)",
      rc == 12 and d["verdict"] == "STALE_HEAD")

rc, d = ci({**base, "required": ["fmt", "test"], "checks": [chk("fmt", "fail"), chk("test", "pass")]})
check("a failed required check is FAIL (rc 13) even when others pass", rc == 13)

rc, o = tool("ci-classify", "/nonexistent/path.json")
check("unreadable input is an error (rc 2)", rc == 2, o)

print()
print("--- record --expect-marker: a result is only about the gate it reached ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    out = Path(td) / "ev"
    GATE = "print('running 1 test'); print('REACHED validate_signature'); " \
           "print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')"
    NOGATE = "print('running 1 test'); print('refused early: missing header'); " \
             "print('test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out')"
    rc, o = tool("record", "run", "--task", "g1", "--out", str(out), "--cwd", str(r),
                 "--expect-marker", "REACHED validate_signature", "--", sys.executable, "-c", GATE, "test")
    check("scenario L: the intended gate was reached -> ACCEPTED", rc == 0, o)
    rc, o = tool("record", "run", "--task", "g2", "--out", str(out), "--cwd", str(r),
                 "--expect-marker", "REACHED validate_signature", "--", sys.executable, "-c", NOGATE, "test")
    check("scenario L: expected error returned but the intended gate never ran -> rejected (rc 5)",
          rc == 5 and "intended-gate-not-reached" in o + (next(iter(out.glob('g2.*.json'))).read_text()), o)

print()
print("--- ci-classify: a failed observation source is unknown, never healthy ---")
rc, d = ci({"observation_error": "gh: HTTP 502",
            "last_known_checks": [chk("fmt", "pass"), chk("test", "pending")]})
check("scenario M: the source failed -> UNKNOWN (rc 14), not healthy",
      rc == 14 and d["verdict"] == "UNKNOWN" and "Not healthy" in d["notes"][0])
check("scenario M: earlier findings are kept, labelled last-known and stale",
      all(r["result"].startswith("LAST_KNOWN_") and "stale" in r["detail"] for r in d["rows"])
      and len(d["rows"]) == 2)

print()
print("--- scope: drift is detected and the recovery PRESERVES before it reverts ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "src").mkdir()
    (r / "src/mine.rs").write_text("fn a(){}\n")
    (r / "other.txt").write_text("somebody else's\n")
    sh(r, "add", "-A")
    sh(r, "commit", "-q", "-m", "more")
    (r / "src/mine.rs").write_text("fn a() { 1 }\n")                # in scope
    (r / "other.txt").write_text("reformatted by a stray cargo fmt\n")  # drift
    (r / "stray.log").write_text("x\n")                              # untracked drift
    before = sh(r, "status", "--porcelain")
    rc, o = tool("scope", "--repo", str(r), "--allow", "src/**")
    d = json.loads(o)
    check("scenario H: out-of-scope changes exit 7 and are listed",
          rc == 7 and {x["path"] for x in d["out_of_scope"]} == {"other.txt", "stray.log"}, o)
    check("scenario H: the in-scope change is not reported as drift", d["in_scope"] == ["src/mine.rs"])
    tracked = next(x for x in d["out_of_scope"] if x["path"] == "other.txt")
    check("scenario H: the recovery note says preserve first, and warns about other sessions",
          "Preserve" in tracked["recovery"] and "Another session" in tracked["recovery"])
    check("scenario H: the check itself changes nothing in the repository",
          sh(r, "status", "--porcelain") == before)
    rc, o = tool("scope", "--repo", str(r), "--allow", "src/**", "--allow", "other.txt", "--allow", "stray.log")
    check("everything in scope: exit 0", rc == 0, o)
    for pat in ("[[:alpha:]]tray.log", "[!x]tray.log", "[a-z]tray.log", "{stray,x}.log", "stray\\\\.log", "[z-a]tray.log"):
        rc, o = tool("scope", "--repo", str(r), "--allow", "src/**", "--allow", "other.txt", "--allow", pat)
        check(f"--allow {pat!r} never admits more than it says: the file stays out of scope", rc == 7 and "stray.log" in o, o)
    (r / "stray.log").rename(r / "[id].log")
    rc, o = tool("scope", "--repo", str(r), "--allow", "src/**", "--allow", "other.txt", "--allow", "[id].log")
    check("a file name that holds brackets is allowed by its own name", rc == 0, o)

print()
with tempfile.TemporaryDirectory() as td:
    r, hidden, seen = repo(td), Path(td) / ".ssh/MEMORY.md", Path(td) / "notes/MEMORY.md"
    for f in (hidden, seen):
        f.parent.mkdir()
        f.write_text("one\n")
    for what, files, state, code in (("read", [seen], "covered", 0), ("skipped as sensitive", [hidden], "partial", 6),
                                     ("read once and skipped once", [seen, hidden], "partial", 6)):
        cf = Path(td) / "cfg-memory.json"
        tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude", *(x for f in files for x in ("--user-file", str(f))))
        got = json.loads(cf.read_text())["surfaces"]["memory-index"]
        rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only", "--require", "memory-index")
        check(f"a MEMORY.md that was {what}: memory-index is {state}, and requiring it exits {code}", got == state and rc == code, (got, rc, o[:200]))

with tempfile.TemporaryDirectory() as td:
    r, ev = repo(td), Path(td) / "ev dir"
    ev.mkdir()
    names = ("d/it's.txt", "e/it's.txt", "d%2Fit's.txt", "n", "n.staged", "staged.n")
    for n in names:
        (r / n).parent.mkdir(exist_ok=True)
        (r / n).write_text("one\n")
    sh(r, "add", "-A")
    sh(r, "commit", "-q", "-m", "names")
    for n in names:
        (r / n).write_text(f"staged {n}\n")
        sh(r, "add", n)
        (r / n).write_text("one\n")                # the staged edit is now visible in the index only
    (r / "a.txt").write_text("not staged\n")
    sh(r, "config", "diff.external", "true")
    rc, o = tool("scope", "--repo", str(r), "--allow", "none")
    todo, before = {x["path"]: x["recovery"] for x in json.loads(o)["out_of_scope"]}, sh(r, "status", "--porcelain")
    check("staged edits whose working file was put back are out of scope too", rc == 7 and set(todo) == {*names, "a.txt"}, o)
    for path, text in todo.items():
        subprocess.run(["sh", "-c", text.split("worktree: ")[1].split(" ; ")[0].replace("<evidence-dir>", "'" + str(ev) + "'")], cwd=r, check=True)
    check("following the advice changes nothing in the worktree", sh(r, "status", "--porcelain") == before)
    sh(r, "reset", "-q", "--hard")
    check("each changed file got patches of its own", len(list(ev.iterdir())) == 14, sorted(f.name for f in ev.iterdir()))
    for f in ev.iterdir():
        if f.stat().st_size:
            sh(r, "apply", str(f))
    check("the saved patches bring back staged and unstaged edits alike",
          (r / "a.txt").read_text() == "not staged\n" and all((r / n).read_text() == f"staged {n}\n" for n in names))

# A path git calls deleted while something else stands there: no diff shows that content, so the advice has to name it. And no advice
# may contain a command that discards anything, whatever the status.
SAVES = re.compile(r"git(?: -c [\w.]+=\w+)* --literal-pathspecs diff (?:--cached )?(?:--[\w=-]+ )*HEAD -- \S+ > <evidence-dir>/\S+|git show :\S+")
RUNS = re.compile(r"\b(git [-a-z]\S*|cp|mv|rm|dd|tee|install|rsync|ln|unlink|checkout|restore|reset|clean|stash)\b(?! is told)|[>|`]|\$\(")
def other_commands(advice):
    """What looks like a command in the advice, apart from the ones that only save."""
    return [m.group(0) for m in RUNS.finditer(SAVES.sub("", advice)) if m.group(0) not in ("git is", "git records")]
def on_disk(r, kind):
    """Put new content where HEAD has t/f.txt; return the path the advice must name."""
    f = r / "t/f.txt"
    if kind in ("kept", "ignored"):
        sh(r, "rm", "-q", "--cached", "t/f.txt"); f.write_text("only copy\n")
        if kind == "ignored":
            (r / ".git/info/exclude").write_text("f.txt\n")
        return "t/f.txt"
    if kind == "a link to its directory":
        (r / "t").rename(r / "moved"); (r / "t").symlink_to("moved"); return "t"
    f.unlink()
    if kind == "a directory now":
        f.mkdir(); (f / "x").write_text("only copy\n"); return "t/f.txt"
    (r / "t").rmdir(); (r / "t").write_text("only copy\n"); return "t"
for kind in ("kept", "ignored", "a directory now", "its directory is a file now", "a link to its directory"):
    with tempfile.TemporaryDirectory() as td:
        r = repo(td); (r / "t").mkdir(); (r / "t/f.txt").write_text("one\n"); sh(r, "add", "-A"); sh(r, "commit", "-q", "-m", "t")
        new = on_disk(r, kind)
        text = [x["recovery"] for x in json.loads(tool("scope", "--repo", str(r), "--allow", "none")[1])["out_of_scope"] if (x["path"], x["status"]) == ("t/f.txt", "D")][0]
        check(f"a deletion with other content on disk ({kind}): the advice names it and says the patches may not hold it", f"but {new} is on disk and the patches may not hold" in text, text)
with tempfile.TemporaryDirectory() as td:
    r = repo(td); names = ("mod", "gone", "staged", "both", "uncached", "type", "nested", "hid")
    for n in names:
        (r / n).write_text("one\n")
    sh(r, "add", "-A"); sh(r, "commit", "-q", "-m", "n")
    for n in ("mod", "staged", "both", "hid"):
        (r / n).write_text("two\n")
    sh(r, "add", "staged", "both", "hid"); (r / "both").write_text("three\n"); (r / "gone").unlink(); sh(r, "rm", "-q", "--cached", "uncached")
    sh(r, "update-index", "--assume-unchanged", "hid"); (r / "hid").write_text("three\n")
    (r / "type").unlink(); (r / "type").symlink_to("mod"); (r / "nested").unlink(); (r / "nested").mkdir(); sh(r / "nested", "init", "-q")
    sh(r / "nested", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "--allow-empty", "-m", "x")
    (r / "new").write_text("n\n"); (r / "lost").write_text("n\n"); sh(r, "add", "new", "lost"); (r / "lost").unlink(); (r / "loose").write_text("n\n")
    got = [(x["status"], x["path"], x["recovery"]) for x in json.loads(tool("scope", "--repo", str(r), "--allow", "none")[1])["out_of_scope"]]
    check("scope: every kind of change is listed in this test", {p for _, p, _ in got} == {*names, "new", "lost", "loose"} and len({s for s, _, _ in got}) >= 8, [g[:2] for g in got])
    check("scope: no advice contains a command other than the ones that save", not [g for g in got if other_commands(g[2])], [(g, other_commands(g[2])) for g in got if other_commands(g[2])])
    check("scope: the advice says what the patches do not hold", all("the patches do not hold nested repositories" in t for st, p, t in got if p in ("mod", "gone", "staged", "both", "type", "nested")), got)
    check("that check itself sees other commands", all(other_commands(x) for x in ("cp -a -- f <evidence-dir>/f", "git show HEAD:f > f", "git checkout HEAD -- f", "git -c a.b=c restore f", "x > f")))

with tempfile.TemporaryDirectory() as td:
    r = repo(td); (r / "c").write_text("one\n"); (r / ":x").write_text("one\n"); sh(r, "add", "-A"); sh(r, "commit", "-q", "-m", "c"); sh(r, "checkout", "-q", "-b", "o")
    (r / "c").write_text("two\n"); sh(r, "commit", "-qam", "o"); sh(r, "checkout", "-q", "-"); (r / "c").write_text("three\n"); sh(r, "commit", "-qam", "m")
    subprocess.run(["git", "merge", "-q", "o"], cwd=r, capture_output=True, env={**os.environ, "GIT_AUTHOR_NAME": "t", "GIT_AUTHOR_EMAIL": "t@t", "GIT_COMMITTER_NAME": "t", "GIT_COMMITTER_EMAIL": "t@t"})
    (r / ":x").write_text("two\n"); (r / "a").write_text("staged\n"); sh(r, "add", "a"); (r / "a").unlink(); (r / "a").mkdir(); (r / "a/in").write_text("only copy\n")
    how = {x["path"]: (x["status"], x["recovery"]) for x in json.loads(tool("scope", "--repo", str(r), "--allow", "none")[1])["out_of_scope"]}
    check("scope: an unmerged file gets advice that only saves", how["c"][0] == "UU" and not other_commands(how["c"][1]), how)
    check("scope: a directory where an added file was is named", how["a"][0] == "AD" and "but a is on disk" in how["a"][1], how)
    ev = Path(td) / "ev"; ev.mkdir()
    subprocess.run(["sh", "-c", how[":x"][1].split("worktree: ")[1].split(" ; ")[0].replace("<evidence-dir>", str(ev))], cwd=r, check=True)
    check("scope: a name that git could read as a pattern is saved as a name", "+two" in (ev / "worktree.:x.patch").read_text())
with tempfile.TemporaryDirectory() as td:
    r = repo(td); f = r / "a.txt"; f.write_text("one\n"); sh(r, "config", "core.trustctime", "false"); sh(r, "config", "core.checkStat", "minimal")
    os.utime(f, (1_700_000_000, 1_700_000_000)); sh(r, "update-index", "--refresh"); time.sleep(1.1); f.write_text("two\n"); os.utime(f, (1_700_000_000, 1_700_000_000))
    text = json.loads(tool("scope", "--repo", str(r), "--allow", "none")[1])["out_of_scope"][0]["recovery"]; ev = Path(td) / "ev"; ev.mkdir()
    subprocess.run(["sh", "-c", text.split("worktree: ")[1].split(" ; ")[0].replace("<evidence-dir>", str(ev))], cwd=r, check=True)
    check("scope: an edit the repository's settings hide from git is in the patch", "+two" in (ev / "worktree.a.txt.patch").read_text(), text)
print()
print("--- ownership: overlapping writers are found before they collide ---")
def own(tasks):
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "t.json"
        p.write_text(json.dumps({"tasks": tasks}))
        rc, o = tool("ownership", str(p))
        return rc, json.loads(o)["conflicts"] if o.strip().startswith("{") else o
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["icn/crates/icn-trust/**"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["icn/crates/icn-trust/src/lib.rs"]}])
check("scenario Q: two writers on overlapping paths in one worktree conflict (rc 8)",
      rc == 8 and c[0]["kind"] == "overlapping writers", str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["docs/**"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["scripts/**"]}])
check("disjoint paths in one worktree do not conflict", rc == 0 and c == [], str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["docs/**"]},
             {"id": "b", "agent": "y", "worktree": "/w2", "paths": ["docs/**"]}])
check("the same paths in different worktrees do not conflict on files", rc == 0, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["docs/*.md"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["docs/sub/x.md"]}])
check("a single-star glob does not reach into a subdirectory (no false conflict)", rc == 0 and c == [], str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["docs/*.md"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["docs/readme.md"]}])
check("a glob that does match a literal path conflicts", rc == 8, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["icn/crates"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["icn/crates/icn-trust/src/lib.rs"]}])
check("a directory owns the files beneath it", rc == 8, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["icn/crates-extra/x.rs"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["icn/crates"]}])
check("a sibling that merely shares a name prefix is not a conflict", rc == 0, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["src/**/*.rs"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["src/foo"]}])
check("a glob that can match beneath an owned directory conflicts", rc == 8, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["src/*/lib.rs"]},
             {"id": "b", "agent": "y", "worktree": "/w1", "paths": ["docs/foo"]}])
check("a glob rooted elsewhere does not", rc == 0, str(c))
with tempfile.TemporaryDirectory() as td, tempfile.TemporaryDirectory() as away:
    r = repo(td)
    for f in ("src/foo.rs", "src/deep/bar.rs", "other/x.rs", "docs/a.md"):
        (r / f).parent.mkdir(parents=True, exist_ok=True)
        (r / f).write_text("x\n")
    for link, to in (("alias", "src"), ("again", "alias"), ("one.rs", "src/foo.rs"), ("src/in", "../other"), ("out1", away),
                     ("out2", away), ("loop", "loop")):
        (r / link).symlink_to(to)
    for how in ("untracked links", "tracked links", "a directory that is no git checkout"):
        if how == "tracked links":
            sh(r, "add", "-A")
            sh(r, "commit", "-q", "-m", "links")
        elif how != "untracked links":
            (r / ".git").rename(Path(td) / "moved.git")
        for x, y, clash in (("src/foo.rs", "alias/foo.rs", True), ("src/foo.rs", "again/foo.rs", True), ("src/foo.rs", "one.rs", True),
                            ("src/foo.rs", "alias/*.rs", True), ("src/foo.rs", "al*/foo.rs", True), ("src/**", "alias/deep/bar.rs", True),
                            ("src/new.rs", "alias/new.rs", True), ("other/x.rs", "src/**", True), ("other/x.rs", "src", True),
                            ("other/x.rs", "alias/in/x.rs", True), ("out1/f", "out2/f", True), ("loop/f", "docs/a.md", True),
                            ("src/foo.rs", "alias/deep/bar.rs", False), ("docs/**", "alias/**", False), ("src/deep/bar.rs", "alias/*.rs", False), ("other/x.rs", "src/foo.rs", False),
                            ("out1/f", "out2/g", False), ("docs/a.md", "other/x.rs", False)):
            for p, q in ((x, y), (y, x)):
                rc, c = own([{"id": "a", "agent": "x", "worktree": str(r), "paths": [p]},
                             {"id": "b", "agent": "y", "worktree": str(r), "paths": [q]}])
                check(f"{how}: {p} and {q} {'are one place' if clash else 'do not meet'}", rc == (8 if clash else 0), str(c))
with tempfile.TemporaryDirectory() as td:
    top = Path(os.path.realpath(td))
    for d in ("shared", "w1/sub", "w[2]", "plain1/src", "plain2/src"):
        (top / d).mkdir(parents=True)
    (top / "w1/src").symlink_to(top / "shared")
    (top / "w[2]/lib").symlink_to(top / "shared")
    for w1, p1, w2, p2, clash in (("w1", "src/a.rs", "w[2]", "lib/a.rs", True), ("w1", "src/*.rs", "w[2]", "lib/a.rs", True),
                                  ("w1", "**", "w[2]", "lib/a.rs", True), ("w1", "sub/x.rs", "w1/sub", "x.rs", True),
                                  ("w1", "src/a.rs", "shared", "a.rs", True), ("w1", ".", "w1/sub", "x.rs", True),
                                  ("w1", "src/a.rs", "w[2]", "lib/b.rs", False), ("plain1", "src/**", "plain2", "src/**", False),
                                  ("plain1", "src/a.rs", "plain2", "src/a.rs", False), ("w1", "other/x.rs", "w1/sub", "x.rs", False)):
        for k in (1, -1):
            one, two = [(w1, p1), (w2, p2)][::k]
            rc, c = own([{"id": "a", "worktree": str(top / one[0]), "paths": [one[1]]},
                         {"id": "b", "worktree": str(top / two[0]), "paths": [two[1]]}])
            check(f"two worktrees, {one[0]}: {one[1]} and {two[0]}: {two[1]} {'are one place' if clash else 'do not meet'}",
                  rc == (8 if clash else 0), str(c))
with tempfile.TemporaryDirectory() as td:
    top = Path(os.path.realpath(td))
    (top / "shared").mkdir()
    r = repo(str(top))
    (r / ".gitignore").write_text("alias\nbuild/\n"); (r / "alias").symlink_to(top / "shared"); (r / "build").mkdir(); (r / "build/out").symlink_to(top / "shared")
    for pat, other, clash in (("*/*.rs", "a.rs", True), ("alias/a.rs", "a.rs", True), ("build/**", "a.rs", True), ("**", "a.rs", True), ("docs/**", "a.rs", False), ("src/*.rs", "a.rs", False)):
        rcs = [own([{"id": "1", "worktree": str(x), "paths": [p]}, {"id": "2", "worktree": str(y), "paths": [q]}])[0] for x, p, y, q in ((r, pat, top / "shared", other), (top / "shared", other, r, pat))]
        check(f"a link that git ignores counts: {pat} and {other} in the linked directory {'are one place' if clash else 'do not meet'}", rcs == [8 if clash else 0] * 2, rcs)
    (top / "ext").mkdir(); (top / "ext/link").symlink_to(top / "shared"); (top / "ext/back").symlink_to(top / "ext"); (r / "far").symlink_to(top / "ext")
    # far/*/*.md: a pattern that goes through a link is taken to own all that the link leads to
    for pat, other, clash in (("far/*/*.rs", "a.rs", True), ("far/**", "a.rs", True), (str(top / "ext") + "/*/a.rs", "a.rs", True), ("far/*/*.md", "a.rs", True), ("far/*.rs", "a.rs", False)):
        rcs = [own([{"id": "1", "worktree": str(x), "paths": [p]}, {"id": "2", "worktree": str(y), "paths": [q]}])[0] for x, p, y, q in ((r, pat, top / "shared", other), (top / "shared", other, r, pat))]
        check(f"a link inside a linked directory outside the worktree: {pat.replace(str(top), '')} and {other} {'are one place' if clash else 'do not meet'}", rcs == [8 if clash else 0] * 2, rcs)
    (r / "closed").mkdir(); (r / "closed").chmod(0)
    if not os.access(r / "closed", os.R_OK):
        rc, o = own([{"id": "1", "worktree": str(r), "paths": ["*/*.rs"]}, {"id": "2", "worktree": str(top / "shared"), "paths": ["a.rs"]}])
        check("a directory that cannot be listed may hold links: no answer", rc == 2 and "cannot be judged" in o, (rc, o))
    (r / "closed").chmod(0o755)
with tempfile.TemporaryDirectory() as td:
    # names that look like patterns, and places that cannot be looked at; every pair is one real file unless `same` says otherwise
    top = Path(os.path.realpath(td))
    w = top / "wt"
    for d in ("app", "shared", "app/[id]", "app/{q}", "p", "n\nl"):
        (w / d).mkdir(parents=True)
    (w / "sites/[[...all]]").mkdir(parents=True)
    (w / "shared/x.ts").write_text("x")
    for link, to in (("app/[id].ts", "../shared/x.ts"), ("app/{id}.ts", "../shared/x.ts"), ("app/[id]/l", "../../shared"), ("app/{q}/l", "../../shared"),
                     ("to_id", "app/[id]"), ("app/[[...slug]]", "../shared"), ("to_slug", "sites/[[...all]]"), ("app/a]b.ts", "../shared/x.ts"), ("v", "shared"), ("v1", "shared"), ("my", "shared"), ("my dir", "shared"), ("p/l", "../shared"), ("n\nl/f", "../shared/x.ts"), ("root", "/")):
        (w / link).symlink_to(to)
    pair = lambda a, b: [own([{"id": "1", "worktree": str(w), "paths": [x]}, {"id": "2", "worktree": str(w), "paths": [y]}])[0] for x, y in ((a, b), (b, a))]
    for a, b, same in (("app/[id].ts", "shared/x.ts", 8), ("*/{id}.ts", "shared/x.ts", 8), ("app/[id]/l/x.ts", "shared/x.ts", 8), ("app/[id]", "shared/x.ts", 8),
                       ("app/[[...slug]]/*.ts", "shared/x.ts", 8), ("to_slug/p.ts", "sites/[[...all]]/*.ts", 8), ("*/a]b.ts", "shared/x.ts", 8), ("v{1..2}/x.ts", "shared/x.ts", 8), ("my\\ dir/x.ts", "shared/x.ts", 8), ("v**", "shared/x.ts", 8), ("app/a]*.ts", "shared/x.ts", 8),
                       ("{../wt/shared,app}/x.ts", "shared/x.ts", 2), ("app/{..,b}/shared/x.ts", "shared/x.ts", 2), ("{.,x}./wt/shared/x.ts", "shared/x.ts", 2), ("../wt/{app,shared}/x.ts", "shared/x.ts", 8),
                       ("app/{q}/l/*.ts", "shared/x.ts", 8), ("to_id/p.ts", "app/[id]/p.ts", 8), ("n*/f", "shared/x.ts", 8), ("**/f", "shared/x.ts", 8),
                       ("root/t*/**/x.ts", "shared/x.ts", 8), ("/t*/**/p/l/x.ts", "shared/x.ts", 8), ("app/[id].ts", "docs/[slug].md", 0), ("app/{q}/a.ts", "app/{r}/a.ts", 0),
                       ("app/**/../x.ts", "shared/x.ts", 2), ("app/a{1..3}/../../shared/x.ts", "shared/x.ts", 2), ("app/@(a|b).ts", "shared/x.ts", 2), ("a\ud800", "shared/x.ts", 2)):
        got = pair(a, b); check(f"ownership: {a!r} and {b!r} give {same}", got == [same] * 2, got)
    if os.geteuid():
        for mode, a in ((0o000, "p/l/*.ts"), (0o000, "p/l/x.ts"), (0o444, "p/**")):
            (w / "p").chmod(mode); got = pair(a, "shared/x.ts"); (w / "p").chmod(0o755)
            check(f"ownership: {a} behind a directory of mode {mode:o} is not called free", 0 not in got and 1 not in got, got)
        (top / "wt").rename(top / "in"); (top / "shut").mkdir(); (top / "shut").chmod(0)
        rc, o = own([{"id": "1", "worktree": str(top / "shut/w"), "paths": ["a"]}]); (top / "shut").chmod(0o755)
        check("ownership: a worktree that cannot be looked at is an error", rc == 2, (rc, o))
    rc, o = own([{"id": "1", "worktree": "/a\ud800", "paths": ["a"]}]); check("ownership: a worktree that is not valid text is an error", rc == 2, (rc, o))
    # `l/../d` is other/d, not wt/d; a link from there leads back into wt/d, whose own link must still be followed
    b = top / "back"
    for d in ("wt/d", "other/e", "other/d", "third"):
        (b / d).mkdir(parents=True)
    for link, to in (("wt/l", "../other/e"), ("other/d/k", "../../wt/d"), ("wt/d/m", "../../third")):
        (b / link).symlink_to(to)
    rc, o = own([{"id": "1", "worktree": str(b / "wt"), "paths": ["l/../d"]}, {"id": "2", "worktree": str(b), "paths": ["third/x"]}])
    check("ownership: a path that climbs out of a link is followed where it really goes", rc == 8, (rc, o))
    hard = top / "hard"
    for d in ("src", "gen/deep", "other"):
        (hard / d).mkdir(parents=True)
    for f in ("src/a.rs", "src/b.rs", "other/x.rs"):
        (hard / f).write_text("x\n")
    for new in ("a2.rs", "gen/deep/a.rs", "gen/[a].rs"):
        os.link(hard / "src/a.rs", hard / new)
    os.link(hard / "other/x.rs", top / "elsewhere.rs")
    (hard / "to").symlink_to("gen")
    for x, y, clash in (("src/a.rs", "a2.rs", True), ("src/*.rs", "a2.rs", True), ("src", "gen", True), ("src/a.rs", "gen/**", True), ("src/**", "gen/*/a.rs", True), ("src/a.rs", "gen/[a].rs", True),
                        ("src/a.rs", "to/deep/a.rs", True), ("src/b.rs", "a2.rs", False), ("src/b*", "gen/**", False), ("other", "src", False), ("other/x.rs", "a2.rs", False)):
        for p, q in ((x, y), (y, x)):
            rc, o = own([{"id": "1", "worktree": str(hard), "paths": [p]}, {"id": "2", "worktree": str(hard), "paths": [q]}])
            check(f"ownership: hard links: {p} and {q} {'hold one file' if clash else 'do not meet'}", rc == (8 if clash else 0), (rc, o))
    rc, o = own([{"id": "1", "worktree": str(hard), "paths": ["src/a.rs", "a2.rs"]}, {"id": "2", "worktree": str(hard), "paths": ["src/b.rs"]}])
    check("ownership: one task may own both names of a file", rc == 0, (rc, o))
    (top / "c1").mkdir()
    c1, c2 = repo(str(top / "c1")), top / "c2"
    sh(top, "clone", "-q", str(c1), str(c2))
    check("ownership: a local clone shares hard-linked objects", any(f.stat().st_nlink > 1 for f in (c2 / ".git/objects").rglob("*") if f.is_file()))
    rc, o = own([{"id": "1", "worktree": str(c1), "paths": ["."]}, {"id": "2", "worktree": str(c2), "paths": ["."]}])
    check("ownership: ... which is no overlap", rc == 0, (rc, o))
    names, t0 = top / "names", time.time()
    for d in ("src", "gen"):
        (names / d).mkdir(parents=True)
    for i in range(2000):
        (names / f"src/{i}.o").write_text("")
        os.link(names / f"src/{i}.o", names / f"gen/{i}.o")
    rc, o = own([{"id": d, "worktree": str(names), "paths": [f"{d}/*.{d[0]}{i}" for i in range(10)]} for d in ("src", "gen")])
    check("ownership: two thousand hard links and ten patterns each, no overlap, in reasonable time", rc == 0 and time.time() - t0 < 30, (rc, time.time() - t0))
    many, t0 = top / "many", time.time()
    for side in "ab":
        (many / side).mkdir(parents=True)
        for i in range(1000):
            (many / f"t/{side}{i}").mkdir(parents=True)
            (many / f"{side}/l{i}").symlink_to(f"../t/{side}{i}")
    rc, o = own([{"id": x, "worktree": str(many), "paths": [f"{x}/**/*.ts"]} for x in "ab"])
    check("ownership: two times a thousand links, no overlap, in reasonable time", rc == 0 and time.time() - t0 < 60, (rc, time.time() - t0))

print("--- config: instruction files behind linked directories")


def linked_case(name, setup, edit, want):
    with tempfile.TemporaryDirectory() as td:
        top = Path(os.path.realpath(td))
        r, e, rec = repo(str(top)), top / "ext", top / "c.json"
        e.mkdir()
        (e / "CLAUDE.md").write_text("one")
        setup(r, e)
        tool("config", "snapshot", "--repo", str(r), "--provider", "claude", "--out", str(rec))
        got = []
        for step in (lambda r, e: None, edit):
            step(r, e)
            got.append(tool("config", "check", str(rec), "--require", "instruction-files", "--declared-scope-covered-only")[0])
        if (e / "shut").is_dir():
            (e / "shut").chmod(0o755)
        check(f"linked directory: {name}", tuple(got) == want, got)


def far_link(r, e):
    (e.parent / "far").mkdir()
    (e.parent / "far/CLAUDE.md").write_text("1")
    for link, to in ((e / "more", e.parent / "far"), (e / "back", r), (e / "loop", e), (r / "sub", e)):
        link.symlink_to(to)


def two_inside(r, e):
    for n in "de":
        (r / n).mkdir()
        (r / n / "CLAUDE.md").write_text(n)
    (r / "l").symlink_to("d")


def many(r, e):
    (e / "many").mkdir()
    for i in range(20050):
        (e / f"many/{i}").touch()
    (r / "l").symlink_to(e)


linked_case("`.claude` is a link, its CLAUDE.md is edited", lambda r, e: (r / ".claude").symlink_to(e), lambda r, e: (e / "CLAUDE.md").write_text("two"), (0, 3))
linked_case("another file there is edited", lambda r, e: (r / "l").symlink_to(e), lambda r, e: (e / "notes.txt").write_text("two"), (0, 0))
linked_case("an instruction file is added below it", lambda r, e: ((e / "a/b").mkdir(parents=True), (r / "l").symlink_to(e)), lambda r, e: (e / "a/b/AGENTS.md").write_text("two"), (0, 3))
linked_case("git ignores the link", lambda r, e: ((r / ".gitignore").write_text("l\n"), (r / "l").symlink_to(e)), lambda r, e: (e / "CLAUDE.md").write_text("two"), (0, 3))
linked_case("a link behind the link, with loops", far_link, lambda r, e: (e.parent / "far/CLAUDE.md").write_text("2"), (0, 3))
linked_case("a link inside the checkout now leads elsewhere", two_inside, lambda r, e: ((r / "l").unlink(), (r / "l").symlink_to("e")), (0, 3))
linked_case("too large to look through: not covered", many, lambda r, e: None, (6, 6))
if os.geteuid():
    linked_case("part of it cannot be listed any more", lambda r, e: ((e / "shut").mkdir(), (r / "l").symlink_to(e)), lambda r, e: (e / "shut").chmod(0), (0, 6))
with tempfile.TemporaryDirectory() as td:
    for n in (b"new\nline", b"nel\xc2\x85x", b"bad\xff", "\u00e9 ok".encode()):
        d = Path(td) / str(len(os.listdir(td)))
        d.mkdir()
        Path(os.fsdecode(os.path.join(os.fsencode(d), n))).write_text("x")
        rcs = tool("seal", "create", str(d))[0], tool("seal", "verify", str(d))[0]
        check(f"seal: the file name {n!r} is {'sealed' if n.endswith(b'ok') else 'refused, not sealed in a way that cannot be verified'}", rcs == ((0, 0) if n.endswith(b"ok") else (10, 10)), rcs)

f = Path(tempfile.mkdtemp()) / "t.json"
f.write_text(json.dumps({"tasks": [{"id": "a", "worktree": "/not/here", "paths": ["a"]}, {"id": "b", "worktree": "/not/here", "paths": ["b"]}]}))
rc, o = tool("ownership", str(f))
check("a worktree that is not on this host: the answer says that links were not checked",
      rc == 0 and json.loads(o)["links_not_checked"]["worktrees"] == ["/not/here"], o)
shutil.rmtree(f.parent)

with tempfile.TemporaryDirectory() as td:
    (Path(td) / "src").mkdir()
    (Path(td) / "src/notes.md").write_text("x")
    rc, c = own([{"id": "a", "agent": "x", "worktree": td, "paths": ["src/**/*.rs"]},
                 {"id": "b", "agent": "y", "worktree": td, "paths": ["src/notes.md"]}])
    check("a path known to be a plain file has nothing beneath it (no false conflict)", rc == 0, str(c))
    alias = Path(td) / "alias"
    alias.symlink_to(Path(td) / "src")
    for what, other in (("a trailing slash", f"{td}/src/"), ("a dot segment", f"{td}/./src"), ("a symlink", str(alias))):
        rc, c = own([{"id": "a", "agent": "x", "worktree": f"{td}/src", "paths": ["lib"]},
                     {"id": "b", "agent": "y", "worktree": other, "paths": ["lib/foo.rs"]}])
        check(f"one worktree spelled with {what} is still one worktree", rc == 8, str(c))
    rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["a/**"], "cargo_target": f"{td}/src"},
                 {"id": "b", "agent": "y", "worktree": "/w2", "paths": ["b/**"], "cargo_target": str(alias)}])
    check("one Cargo target under two spellings is still shared", rc == 8 and c[0]["kind"] == "shared cargo target", str(c))
for x, y, want in (("src/[ab].rs", "src/a.rs", 8), ("src/[ab].rs", "src/c.rs", 0), ("src/[!ab].rs", "src/c.rs", 8), ("src/[!ab].rs", "src/a.rs", 0),
                   ("src/[a-c]x/**", "src/bx", 8), ("src/[[:alpha:]].rs", "src/a.rs", 8), ("app/[id].ts", "app/[id].ts", 8),
                   ("app/[id].ts", "app/i.ts", 8), ("src/{a,b}.rs", "src/a.rs", 8), ("src/{a,b}.rs", "src/c.rs", 0), ("{src,docs}/**", "docs/x.md", 8),
                   ("src/{a,b{c,d}}.rs", "src/bd.rs", 8), ("src/{a}.rs", "src/{a}.rs", 8), ("src/\\a.rs", "src/a.rs", 8), ("src/\\a.rs", "docs/a.rs", 0),
                   ("src/" + "{a,b}" * 12, "src/x", 8), ("src/a[.rs", "src/a[.rs", 8)):
    for one, two in ((x, y), (y, x)):
        rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": [one]}, {"id": "b", "agent": "y", "worktree": "/w1", "paths": [two]}])
        check(f"{one!r} and {two!r}: {'conflict' if want else 'no conflict'}", rc == want, str(c))
for whole in (".", "./", "src/.."):
    for part in ("src/foo.rs", "src/**/*.rs"):
        rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": [whole]},
                     {"id": "b", "agent": "y", "worktree": "/w1", "paths": [part]}])
        check(f"owning {whole!r} owns {part!r}", rc == 8, str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["a/**"], "cargo_target": "/t"},
             {"id": "b", "agent": "y", "worktree": "/w2", "paths": ["b/**"], "cargo_target": "/t"}])
check("scenario F: two builds sharing one Cargo target conflict even in different worktrees",
      rc == 8 and c[0]["kind"] == "shared cargo target", str(c))
rc, c = own([{"id": "a", "agent": "x", "worktree": "/w1", "paths": ["a/**"]},
             {"id": "b", "agent": "x", "worktree": "/w1", "paths": ["b/**"]}])
check("the same agent twice in one worktree is flagged", rc == 8 and c[0]["kind"].startswith("same agent"))

print()
print("--- frame: after a reboot the recorded builds are gone, and the frame says so ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    f = Path(td) / "frame.json"
    snapshot(r, f)
    fr = json.loads(f.read_text())
    fr["active_builds"] = [{"pid": 999999, "exe": "cargo", "cwd": str(r)}]   # a pid that is not running
    f.write_text(json.dumps(fr))
    rc, o = tool("frame", "check", str(f))
    check("scenario O: a recorded build that no longer exists is reported (finished or died?)",
          "no longer running" in o and "did they finish or die" in o, o)

print()
print("--- review: a review is about one head ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    rv = Path(td) / "rv.json"
    rc, o = tool("review", "bind", "--repo", str(r), "--out", str(rv), "--reviewer", "agent-b", "--author", "agent-a")
    rc, o = tool("review", "check", str(rv))
    check("scenario E: a review of the unchanged head is VALID and independent", rc == 0 and "independent" in o, o)
    (r / "a.txt").write_text("changed after review\n")
    sh(r, "commit", "-q", "-am", "post-review change")
    rc, o = tool("review", "check", str(rv))
    check("scenario E: the head moved after the review -> STALE (rc 3)", rc == 3 and "STALE" in o, o)
    sh(r, "reset", "-q", "--hard", "HEAD~1")
    rc, o = tool("review", "check", str(rv))
    check("returning to the reviewed head makes it VALID again", rc == 0, o)
    rc, o = tool("review", "bind", "--repo", str(r), "--out", str(rv), "--reviewer", "agent-a", "--author", "agent-a")
    rc, o = tool("review", "check", str(rv))
    check("a self-review is not independent (rc 5)", rc == 5 and "NOT independent" in o, o)
    (r / "dirty.txt").write_text("x\n")
    rc, o = tool("review", "check", str(rv))
    check("an uncommitted change after the review is STALE too", rc == 3, o)

print()
print("--- session-state: absence of a registration is not absence of a session ---")
def sess(doc):
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "s.json"
        p.write_text(json.dumps(doc))
        rc, o = tool("session-state", str(p))
        return {s["id"]: s for s in json.loads(o)["sessions"]}
st = sess({"this_host": "dev", "now": 10000, "stale_after_s": 900, "sessions": [
    {"id": "loc", "host": "dev", "registration": "ok", "last_seen": 9900},
    {"id": "rem", "host": "hostb", "registration": "ok", "last_seen": 9900},
    {"id": "old", "host": "dev", "registration": "ok", "last_seen": 1000},
    {"id": "done", "host": "dev", "registration": "ok", "last_seen": 9990, "ended": "clean"},
    {"id": "dead", "host": "dev", "registration": "ok", "last_seen": 9990, "ended": "abnormal"},
    {"id": "failed-but-running", "host": "hostb", "registration": "failed", "observed": True},
    {"id": "cant-ask", "host": "hostb", "registration": "failed", "source_reachable": False},
    {"id": "nothing", "host": "dev"}]})
check("scenario I: local vs remote registrations are host-qualified",
      st["loc"]["state"] == "registered-local" and st["rem"]["state"] == "registered-remote")
check("a silent registration is stale", st["old"]["state"] == "stale")
check("clean end is completed; abnormal end is interrupted",
      st["done"]["state"] == "completed" and st["dead"]["state"] == "interrupted")
check("a failed registration with live evidence is OBSERVED and says so",
      st["failed-but-running"]["state"] == "observed" and "does not mean there is no session" in st["failed-but-running"]["why"])
check("an unreachable source is UNAVAILABLE and says absence is not shown",
      st["cant-ask"]["state"] == "unavailable" and "NOT shown" in st["cant-ask"]["why"])
check("no evidence at all is unknown, not 'none'", st["nothing"]["state"] == "unknown")

st = sess({"this_host": "dev", "now": 10000, "sessions": [
    {"id": "one", "host": "dev", "worktree": "/w/a", "registration": "ok", "last_seen": 9990},
    {"id": "two", "host": "dev", "worktree": "/w/a", "registration": "failed", "observed": True},
    {"id": "elsewhere", "host": "hostb", "worktree": "/w/a", "registration": "ok", "last_seen": 9990},
    {"id": "back", "host": "dev", "worktree": "/w/b", "registration": "ok", "last_seen": 9990, "resumed_from": "gone-1"},
    {"id": "cont", "host": "dev", "worktree": "/w/c", "registration": "ok", "last_seen": 9990, "resumed_from": "one"}]})
check("scenario Q: two live sessions on one host+worktree are both flagged as a conflict",
      "conflict" in st["one"] and "conflict" in st["two"] and "one" in st["one"]["conflict"] and "two" in st["one"]["conflict"])
check("the same path on a DIFFERENT host is not a conflict", "conflict" not in st["elsewhere"])
check("a resumed session names what it resumes and says when that is unobserved",
      st["back"]["resumed_from"] == "gone-1" and "cannot confirm it ended" in st["back"]["why"])
check("a resumed session whose predecessor is present carries no warning", "cannot confirm" not in st["cont"]["why"])

print()
print("--- identity: the minimal host-qualified workspace record ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    idf = Path(td) / "id.json"
    rc, o = tool("identity", "snapshot", "--repo", str(r), "--out", str(idf), "--session", "s1", "--scope", "docs/**",
                 "--owner", "agent-a", "--evidence", "/ev/dir", "--state", "running")
    rc, o = tool("identity", "check", str(idf))
    check("a freshly made identity is VALID and has every required field", rc == 0, o)
    rec = json.loads(idf.read_text())
    check("it carries host, worktree, branch, full commit and a timestamp",
          rec["host"] == os.uname().nodename and rec["worktree"] == str(r) and len(rec["commit"]) == 40 and rec["last_observed"].endswith("Z"))
    sh(r, "remote", "add", "origin", "https://synthuser:synthsecret@example.invalid/org/repo.git")
    rc, o = tool("identity", "snapshot", "--repo", str(r), "--out", str(idf), "--session", "s1", "--scope", "docs/**",
                 "--owner", "agent-a", "--evidence", "/ev/dir", "--state", "running")
    txt = idf.read_text()
    check("credentials embedded in the remote URL never reach the identity record",
          "synthsecret" not in txt and "synthuser" not in txt and "example.invalid/org/repo.git" in txt, txt)
    rec = json.loads(txt)
    rec["scope"] = ""
    idf.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(idf))
    check("an identity with an empty scope is INVALID (rc 5)", rc == 5 and "missing scope" in o, o)
    rec.update(scope="x", commit="abc123", host="hostb")
    idf.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(idf))
    check("a short commit and a foreign host are both reported", rc == 5 and "not a full object id" in o and "evidence only" in o, o)
    check("scenario I: an unknown or unreachable host's record is evidence, never proof of absence",
          "evidence only" in o)

print()
print("--- config identity: which configuration would a fresh session load? ---")
# What an unread rule, command, instruction file or user file imports is not known, so `imports` must not be called covered.
for kind in ("an ordinary rule", "a linked directory of rules", "a linked directory of commands", "a rule with a secret-looking name", "a user file with a secret-looking name",
             "an instruction file linked to a secret-looking name", "an instruction file in a folder with a secret-looking name",
             "an instruction file with an import name that is not UTF-8", "an instruction file in UTF-16", "an instruction file in UTF-16 without a mark", "an import in UTF-16"):
    with tempfile.TemporaryDirectory() as td:
        r = repo(td); tree = r / (".claude/commands" if "commands" in kind else ".claude/rules"); tree.mkdir(parents=True); (r / "docs").mkdir()
        (r / "CLAUDE.md").write_text("# C\n"); (r / "extra.md").write_text("one\n"); (r / "docs/rule.md").write_text("@../extra.md\n"); more = ()
        if "a linked directory" in kind:
            (tree / "linked").symlink_to("../../docs")
        elif "linked to a secret" in kind:
            (r / "my-secret-token.md").write_text("@extra.md\n"); (r / "CLAUDE.md").unlink(); (r / "CLAUDE.md").symlink_to("my-secret-token.md")
        elif "not UTF-8" in kind:
            (r / "CLAUDE.md").write_bytes(b"@extra-\xe9.md\n"); (r / "extra.md").unlink(); (r / "extra.md").symlink_to(b"extra-\xe9.md".decode("utf-8", "surrogateescape"))
            (r / "extra.md").write_text("one\n")
        elif "UTF-16" in kind:
            (r / ("first.md" if "an import" in kind else "CLAUDE.md")).write_bytes("@extra.md\n".encode("utf-16-le" if "without" in kind else "utf-16"))
            if "an import" in kind:
                (r / "CLAUDE.md").write_text("@first.md\n")
        elif "in a folder" in kind:
            (r / ".docker").mkdir(); (r / ".docker/CLAUDE.md").write_text("@../extra.md\n")
        elif "user file" in kind:
            (Path(td) / "my-secret-token.md").write_text(f"@{r}/extra.md\n"); more = ("--user-file", str(Path(td) / "my-secret-token.md"))
        else:
            (tree / ("my-secret-token.md" if "secret" in kind else "rule.md")).write_text("@../../extra.md\n")
        rec = Path(td) / "cfg.json"; tool("config", "snapshot", "--repo", str(r), "--provider", "claude", *more, "--out", str(rec))
        ask = lambda: tool("config", "check", str(rec), "--require", "imports", "--declared-scope-covered-only")
        same = ask(); (r / "extra.md").write_text("two\n"); changed = ask(); want = [0, 3] if kind == "an ordinary rule" else [6, 6]
        check(f"imports of {kind}: {'followed' if want[0] == 0 else 'not claimed as covered'}", [same[0], changed[0]] == want, (same, changed))
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    for rel, body in (("CLAUDE.md", "rules v1\n"), ("AGENTS.md", "agents\n"), (".claude/agents/a.md", "agent a\n"),
                      (".claude/skills/s/SKILL.md", "skill s\n"), ("ops/state/truth/agents.json", "{}\n")):
        (r / rel).parent.mkdir(parents=True, exist_ok=True)
        (r / rel).write_text(body)
    sh(r, "add", "-A")
    sh(r, "commit", "-qm", "cfg")
    uf = Path(td) / "user-claude.md"
    uf.write_text("user v1\n")
    cf = Path(td) / "cfg.json"
    rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude", "--user-file", str(uf))
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    rec = json.loads(cf.read_text())
    check("an unchanged checkout is VERIFIED-CURRENT-WITHIN-DECLARED-SCOPE when the caller declares that scope", rc == 0 and "VERIFIED-CURRENT-WITHIN-DECLARED-SCOPE" in o, o)
    check("the identity records provider, commit, generation and registry/instruction hashes",
          rec["provider"] == "claude" and len(rec["commit"]) == 40 and len(rec["generation"]) == 16
          and rec["files"]["ops/state/truth/agents.json"] and rec["files"]["CLAUDE.md"])
    (r / "CLAUDE.md").write_text("rules v2\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("editing CLAUDE.md makes the recorded configuration STALE and names the file",
          rc == 3 and "file CLAUDE.md" in o and "restart" in o, o)
    (r / "CLAUDE.md").write_text("rules v1\n")
    (r / ".claude/agents/a.md").write_text("agent a edited\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("editing an agent file is detected through the tree digest", rc == 3 and "tree .claude/agents" in o, o)
    (r / ".claude/agents/a.md").write_text("agent a\n")
    (r / ".claude/agents/b.md").write_text("new agent\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("ADDING an agent file is detected too", rc == 3 and "tree .claude/agents" in o, o)
    (r / ".claude/agents/b.md").unlink()
    (r / ".claude/agents/a.md").rename(r / ".claude/agents/renamed.md")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("renaming an agent file with identical content is still a change (a different agent name loads)",
          rc == 3 and "tree .claude/agents" in o, o)
    (r / ".claude/agents/renamed.md").rename(r / ".claude/agents/a.md")
    uf.write_text("user v2\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a changed user-level instruction file is detected", rc == 3 and "user file" in o, o)
    uf.write_text("user v1\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("reverting every edit makes the identity CURRENT again", rc == 0, o)
    ext = Path(td) / "shared"
    ext.mkdir()
    (ext / "agent.md").write_text("shared v1\n")
    (r / ".claude/agents/linked.md").symlink_to(ext / "agent.md")
    (r / "nested").mkdir()
    (r / "nested/AGENTS.md").write_text("nested v1\n")
    c2 = Path(td) / "cfg2.json"
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "codex")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "prompt-trees", "--require", "instruction-files")
    check("a linked agent file and a nested AGENTS.md are covered", rc == 0, o)
    (ext / "agent.md").write_text("shared v2\n")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only")
    check("changing the content behind an unchanged link is detected", rc == 3 and "tree .claude/agents" in o, o)
    (ext / "agent.md").write_text("shared v1\n")
    (r / "nested/AGENTS.md").write_text("nested v2\n")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only")
    check("editing a nested AGENTS.md is detected and named", rc == 3 and "nested/AGENTS.md" in o, o)
    (r / "nested/AGENTS.md").write_text("nested v1\n")
    (r / ".codex/skills/x").mkdir(parents=True)
    (r / ".codex/skills/x/SKILL.md").write_text("v1\n")
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "codex")
    (r / ".codex/skills/x/SKILL.md").write_text("v2\n")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only")
    check("editing a Codex skill is detected", rc == 3 and "tree .codex/skills" in o, o)
    shutil.rmtree(r / ".codex")
    (ext / "gate.sh").write_text("#!/bin/sh\nexit 0\n")
    (ext / "gate.sh").chmod(0o755)
    (r / ".claude/hooks").mkdir(exist_ok=True)
    (r / ".claude/hooks/linked-gate.sh").symlink_to(ext / "gate.sh")
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "claude")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "hook-scripts")
    check("a linked hook script that has not changed is current", rc == 0, o)
    (ext / "gate.sh").chmod(0o644)
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "hook-scripts")
    check("a linked hook whose target is no longer executable is a change", rc == 3 and "tree .claude/hooks" in o, o)
    (r / ".claude/hooks/linked-gate.sh").unlink()
    (r / ".claude/skills/linkdir").symlink_to(ext)
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "codex")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "prompt-trees")
    check("a linked directory is not read, so prompt-trees is not covered (rc 6)", rc == 6 and "prompt-trees" in o, o)
    (r / ".claude/skills/linkdir").unlink()
    (r / ".claude/agents/linked.md").unlink()
    (r / "nested/AGENTS.md").unlink()
    (Path(td) / "one.md").write_text("user one\n")
    (Path(td) / "two.md").write_text("user two\n")
    ulink = Path(td) / "user-link.md"
    ulink.symlink_to("one.md")
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "claude", "--user-file", str(ulink))
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "user-files")
    check("a linked user file that has not changed is current", rc == 0, o)
    ulink.unlink()
    ulink.symlink_to("two.md")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "user-files")
    check("retargeting a linked user file is detected", rc == 3 and "user file" in o, o)
    with open(r / ".git/info/exclude", "a") as fh:
        fh.write("ignored-dir/\n")
    (r / "ignored-dir/deep").mkdir(parents=True)
    (r / "ignored-dir/deep/AGENTS.md").write_text("ignored v1\n")
    tool("config", "snapshot", "--repo", str(r), "--out", str(c2), "--provider", "codex")
    (r / "ignored-dir/deep/AGENTS.md").write_text("ignored v2\n")
    rc, o = tool("config", "check", str(c2), "--declared-scope-covered-only", "--require", "instruction-files")
    check("editing a git-ignored nested AGENTS.md is detected and named", rc == 3 and "ignored-dir/deep/AGENTS.md" in o, o)
    shutil.rmtree(r / "ignored-dir")
    rec["host"] = "hostb"
    cf.write_text(json.dumps(rec))
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("an identity recorded on another host is WRONG_HOST (rc 4), not a verdict", rc == 4, o)

print()
print("--- regressions: earlier defects stay fixed ---")
st = sess({"this_host": "h1", "now": 10000, "sessions": [
    {"id": "p1", "host": "h1", "worktree": "/w/x", "registration": "ok", "last_seen": 9990},
    {"id": "p2", "host": "H1", "worktree": "/w/x/", "registration": "ok", "last_seen": 9990},
    {"id": "p3", "host": "h1.local", "worktree": "/w/./x", "registration": "ok", "last_seen": 9990},
    {"id": "nolast", "host": "h2", "worktree": "/w/y", "registration": "ok"}]})
check("the same worktree spelled /w/x and /w/x/ on h1 and H1 is ONE claim: conflict; h1.local is only a POSSIBLE alias of h1 (short vs DNS name)",
      all("conflict" in st[i] for i in ("p1", "p2")) and "conflict" not in st["p3"] and "possible_conflict" in st["p3"], st)
check("a registration with no last_seen is stale, never live", st["nolast"]["state"] == "stale", st["nolast"])
with tempfile.TemporaryDirectory() as td:
    f = Path(td) / "s.json"
    f.write_text(json.dumps({"this_host": "h", "now": "soon", "sessions": []}))
    rc, o = tool("session-state", str(f))
    check("a non-numeric `now` is a clean error (rc 2), not a traceback", rc == 2 and "Traceback" not in o, o)
    f.write_text(json.dumps({"this_host": "h", "now": 1, "sessions": [{"id": "a", "host": "z"}]}))
    rc, o = tool("session-state", str(f))
    check("the output lists which hosts were observed and says an absent host was NOT queried",
          "hosts_in_observation" in o and "NOT queried" in o, o)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "CLAUDE.md").write_text("root\n")
    (r / ".claude/agents").mkdir(parents=True)
    (r / ".claude/agents/a.md").write_text("a\n")
    (r / ".claude/hooks").mkdir()
    (r / ".claude/hooks/h.sh").write_text("echo 1\n")
    (r / "sub").mkdir()
    sh(r, "add", "-A")
    sh(r, "commit", "-qm", "cfg2")
    other = Path(td) / "other"
    other.mkdir()
    cf = Path(td) / "cfg2.json"
    env0 = os.getcwd()
    os.chdir(td)
    (Path(td) / "memo.md").write_text("m1\n")
    rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude", "--user-file", "memo.md")
    os.chdir(other)
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a relative --user-file is recorded RESOLVED, so checking from another cwd still compares the same file",
          rc == 0 and list(json.loads(cf.read_text())["user_files"])[0] == str(Path(td).resolve() / "memo.md"), o)
    (Path(td) / "memo.md").write_text("m2\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("...and an edit to it is STALE from any cwd", rc == 3 and "user file" in o, o)
    (Path(td) / "memo.md").write_text("m1\n")
    os.chdir(env0)
    (r / "sub/CLAUDE.md").write_text("nested\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a NEW nested CLAUDE.md (untracked) is detected", rc == 3 and "instruction file sub/CLAUDE.md" in o, o)
    (r / "sub/CLAUDE.md").unlink()
    (r / "CLAUDE.local.md").write_text("local\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a CLAUDE.local.md is detected", rc == 3 and "CLAUDE.local.md" in o, o)
    (r / "CLAUDE.local.md").unlink()
    (r / ".claude/hooks/h.sh").write_text("echo 2\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("an edited hook script is detected through the .claude/hooks tree", rc == 3 and ".claude/hooks" in o, o)
    (r / ".claude/hooks/h.sh").write_text("echo 1\n")
    os.symlink("a.md", r / ".claude/agents/link.md")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a newly added SYMLINK under .claude/agents is detected", rc == 3 and "tree .claude/agents" in o, o)
    (r / ".claude/agents/link.md").unlink()
    os.symlink("elsewhere.md", r / ".claude/agents/link.md")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a symlink with a different target also changes the digest", rc == 3, o)
    (r / ".claude/agents/link.md").unlink()
    (r / ".claude/hooks/h.sh").chmod(0o755)
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("the executable bit of a hook is part of the identity", rc == 3, o)
    (r / ".claude/hooks/h.sh").chmod(0o644)
    (Path(td) / "CLAUDE.md").write_text("ancestor instructions\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a CLAUDE.md in an ANCESTOR directory is detected", rc == 3 and "instruction file" in o and str(Path(td).resolve() / "CLAUDE.md") in o.replace("//", "/") or (rc == 3 and "instruction file" in o), o)
    (Path(td) / "CLAUDE.md").unlink()
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("removing it makes the identity CURRENT again", rc == 0, o)
    rec = json.loads(cf.read_text())
    del rec["trees"]
    cf.write_text(json.dumps(rec))
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a record missing a required key is rc 2 (unreadable), not a traceback", rc == 2 and "Traceback" not in o, o)

import importlib.util as _iu2
_sp = _iu2.spec_from_file_location("icn_evidence_mod", str(TOOL)); _m = _iu2.module_from_spec(_sp); _sp.loader.exec_module(_m)
for u, why in [("https://user:pa?ss@host/x", "? inside the password"), ("https://user:123/x@host/y", "numeric segment then /"),
               ("https://u:t/ok@host/r", "/ inside the password"), ("https://u:a#b?c/d@host/z", "#, ? and / inside the password"),
               ("https://host/x?access_token=SECRET", "query token"), ("https://user:p#ss@host/x", "# in password"),
               ("https://user:pa/ss@host/x", "/ in password"), ("user:SECRET@host:path", "scp style with password"),
               ("https://user:tok@host/x", "plain userinfo"), ("ssh://git:pw@h/r", "ssh userinfo"), ("https://user:pa@ss@host/x", "@ inside the password")]:
    out = _m.redact_url(u)
    check(f"redact_url removes the secret ({why})", not any(s in out for s in ("SECRET", "ss@", "tok", ":pw", "p#ss", "pa/ss", "pa?", ":123", "t/ok", "a#b", "?c")), out)
check("a clean URL keeps its path", _m.redact_url("https://host/org/repo.git") == "https://host/org/repo.git")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    idf = Path(td) / "id.json"
    tool("identity", "snapshot", "--repo", str(r), "--out", str(idf), "--session", "s", "--scope", "x", "--owner", "o", "--evidence", "e", "--state", "running")
    rec = json.loads(idf.read_text())
    rec["last_observed"] = "yesterday-ish"
    idf.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(idf))
    check("a non-ISO last_observed is INVALID", rc == 5 and "ISO" in o, o)

print()
print("--- regressions: second batch ---")
st = sess({"this_host": "H1.lan", "now": 10000, "sessions": [
    {"id": "ip1", "host": "10.0.0.1", "worktree": "/w/z", "registration": "ok", "last_seen": 9990},
    {"id": "ip2", "host": "10.0.0.2", "worktree": "/w/z", "registration": "ok", "last_seen": 9990},
    {"id": "da", "host": "hostb.a", "worktree": "/w/q", "registration": "ok", "last_seen": 9990},
    {"id": "db", "host": "hostb.b", "worktree": "/w/q", "registration": "ok", "last_seen": 9990},
    {"id": "dd", "host": "h1", "worktree": "//w//d", "registration": "ok", "last_seen": 9990},
    {"id": "de", "host": "H1.local", "worktree": "/w/d/", "registration": "ok", "last_seen": 9990}]})
st2 = sess({"this_host": "x", "now": 10000, "sessions": [
    {"id": "s1", "host": "10", "worktree": "/w/v", "registration": "ok", "last_seen": 9990},
    {"id": "s2", "host": "10.0.0.1", "worktree": "/w/v", "registration": "ok", "last_seen": 9990}]})
check("a bare '10' is not the same machine as the IP 10.0.0.1", "conflict" not in st2["s1"] and "conflict" not in st2["s2"], str(st2))
check("two different IP hosts on the same path are NOT a conflict", "conflict" not in st["ip1"] and "conflict" not in st["ip2"], st)
check("two different dotted hosts (hostb.a / hostb.b) are NOT a conflict", "conflict" not in st["da"] and "conflict" not in st["db"], st)
check("short name vs its FQDN (h1 / H1.local) on one path: a POSSIBLE conflict, never established and never silent",
      "possible_conflict" in st["dd"] and "possible_conflict" in st["de"] and "conflict" not in st["dd"] and "conflict" not in st["de"], st)
check("this_host H1.lan vs a session on `h1`: only possibly this host, so NOT registered-local and its filesystem is not consulted",
      st["dd"]["state"] == "registered-host-unknown" and st["dd"]["worktree_identity"]["resolution"] == "remote-unresolved", st["dd"])
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / ".gitignore").write_text("CLAUDE.local.md\n")
    sh(r, "add", "-A"); sh(r, "commit", "-qm", "ign")
    cf = Path(td) / "c.json"
    tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude")
    (r / "CLAUDE.local.md").write_text("ignored local instructions\n")
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a GITIGNORED root CLAUDE.local.md is still detected", rc == 3 and "CLAUDE.local.md" in o, o)
    (r / "CLAUDE.local.md").unlink()
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("the verdict names what it does NOT cover (settings, mcp, hook-wiring are listed)", rc == 0 and "settings" in o and "mcp" in o and "hook-wiring" in o, o)
    cfg_ok = json.loads(cf.read_text())
    for k, bad in [("instruction_files", []), ("files", []), ("trees", None), ("user_files", 5), ("worktree", None), ("generation", None)]:
        rec = dict(cfg_ok); rec[k] = bad
        cf.write_text(json.dumps(rec))
        rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
        check(f"a wrongly-typed `{k}` is rc 2, never a traceback or CURRENT", rc == 2 and "Traceback" not in o and "CURRENT" not in o, o)
    rec = dict(cfg_ok); rec["worktree"] = td
    cf.write_text(json.dumps(rec))
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("a recorded worktree that is not a git checkout is rc 2", rc == 2, o)
    (r / ".claude").mkdir(exist_ok=True)
    (r / ".claude/agents").mkdir(exist_ok=True)
    (r / ".claude/agents/x.md").write_text("x\n")
    tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude")
    (r / ".claude/agents/x.md").chmod(0)
    rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
    check("an unreadable agent file is UNKNOWN (rc 6), never a traceback and never CURRENT (skipped when running as root)",
          (rc == 6 and "Traceback" not in o and "VERIFIED-CURRENT" not in o) or os.geteuid() == 0, o)
    (r / ".claude/agents/x.md").chmod(0o644)
for u, want in [("https://host/o/r@v1.git", "https://<userinfo-redacted>@v1.git"), ("/srv/git/repo@2.git", "<userinfo-redacted>@2.git"),
                ("https://host:8080/x", "https://host:8080/x"), ("https://github.com/o/r.git", "https://github.com/o/r.git")]:
    check(f"redact_url: {u} -> {want} (an '@' in a PATH over-redacts; it never leaks)", _m.redact_url(u) == want, _m.redact_url(u))

print()
print("--- worktree identity: supplied vs resolved vs canonical; uncertainty is kept ---")
import contextlib


def S(sessions, here="dev", now=10000, machine=None):
    _m.socket = types.SimpleNamespace(gethostname=lambda: machine or here or "dev")       # the machine the tool believes it runs on
    return _m.classify_session({"this_host": here, "now": now, "sessions": [
        {"registration": "ok", "last_seen": 9990, **s} for s in sessions]})["sessions"]


def by(res):
    return {s["id"]: s for s in res}


with tempfile.TemporaryDirectory() as td:
    S([])           # this machine is "dev"
    # `a/link/..` is the parent of what the link leads to, not `a`
    top = Path(os.path.realpath(td))
    for n in ("a", "b"):
        (top / n).mkdir(); sh(top / n, "init", "-q", "-b", "main", ".")
    (top / "b/child").mkdir(); (top / "a/link").symlink_to("../b/child")
    rel = lambda x, y, **k: _m.compare_worktrees(*(_m.resolve_worktree({"host": k.get("host", "dev"), "worktree": str(w)}, "dev", {}) for w in (x, y)))[0]
    check("session-state: a path through a link and `..` is the worktree it really leads to",
          (rel(f"{top}/a/link/..", top / "b"), rel(f"{top}/a/link/..", top / "a"), rel(f"{top}/a/../a", top / "a")) == ("same", "distinct", "same"))
    (top / "b ").mkdir(); sh(top / "b ", "init", "-q", "-b", "main", "."); (top / "alias").symlink_to("b ")
    check("session-state: a directory whose name ends in a space is not the one without it",
          (rel(f"{top}/b ", top / "alias"), rel(f"{top}/b ", top / "b")) == ("same", "distinct") and str(_m.toplevel(top / "b ")) == f"{top}/b ")
    cache: dict = {}
    got = [_m.resolve_worktree({"host": "dev", "worktree": w}, "dev", cache).get("resolved") for w in (f"{top}/a", f"{top}/a/link/..")]
    check("session-state: the two spellings do not share a cached answer", got == [f"{top}/a", f"{top}/b"], got)
    check("session-state: `..` on another host, or in a path that is gone, is undetermined unless the spelling is the same",
          (rel("/x/link/..", "/x", host="far"), rel("/x/link/..", "/y", host="far"), rel("/x/link/..", "/x/link/..", host="far"), rel("/x", "/y", host="far"), rel(f"{top}/gone/..", top / "a"))
          == ("undetermined", "undetermined", "same", "distinct", "undetermined"))
    (top / "a/x.md").write_text("one\n"); (top / "b/x.md").write_text("two\n"); (top / "a/CLAUDE.md").write_text("@x.md and @link/../x.md\n")
    got = _m._imports(top, [top / "a/CLAUDE.md"])
    check("config: `@link/../x.md` is not taken for `@x.md`", len(got) == 2 and len(set(got.values())) == 2, got)


with tempfile.TemporaryDirectory() as td:
    wtb = Path(td) / "wt"
    wtb.mkdir()
    r = wtb / "main"
    r.mkdir()
    sh(r, "init", "-q", "-b", "main", ".")
    (r / "a.txt").write_text("1\n")
    sh(r, "add", "-A"); sh(r, "commit", "-q", "-m", "i")
    lw = wtb / "linked"
    sh(r, "worktree", "add", "-q", str(lw), "-b", "side")
    link = wtb / "via-symlink"
    link.symlink_to(r)
    plain = wtb / "plain"
    plain.mkdir()
    home = wtb / "home"
    (home / "proj").mkdir(parents=True)
    sh(home / "proj", "init", "-q", "-b", "main", ".")
    old_home = os.environ.get("HOME")
    os.environ["HOME"] = str(home)
    me = _m._local_user()
    try:
        x = by(S([{"id": "abs", "host": "dev", "worktree": str(home / "proj")},
                  {"id": "tilde", "host": "dev", "worktree": "~/proj", "user": me}]))
        check("local: `~/proj` and the absolute path are ONE worktree (a conflict, with the reason)",
              "conflict" in x["abs"] and "conflict" in x["tilde"], x)
        x = by(S([{"id": "a", "host": "dev", "worktree": str(r)}, {"id": "b", "host": "dev", "worktree": str(link)}]))
        check("local: a symlink to the same worktree is the same worktree, and says why",
              "conflict" in x["a"] and "different path spellings" in x["a"]["conflict"], x)
        x = by(S([{"id": "a", "host": "dev", "worktree": str(r)}, {"id": "b", "host": "dev", "worktree": str(lw)}]))
        check("local: two LINKED worktrees of one repository are distinct (no conflict)",
              "conflict" not in x["a"] and "conflict" not in x["b"] and "possible_conflict" not in x["a"], x)
        check("...and the identity records the canonical git dir and the shared repository",
              x["a"]["worktree_identity"]["common_dir"] == x["b"]["worktree_identity"]["common_dir"]
              and x["a"]["worktree_identity"]["git_dir"] != x["b"]["worktree_identity"]["git_dir"], x["a"])
        x = by(S([{"id": "a", "host": "dev", "worktree": str(plain)}, {"id": "b", "host": "dev", "worktree": str(plain) + "/"}]))
        check("local: a plain directory (not a checkout) is identified by resolved path and says so",
              "conflict" in x["a"] and "not a git checkout" in " ".join(x["a"].get("uncertainty", [])), x)
        x = by(S([{"id": "a", "host": "dev", "worktree": str(wtb / "nope")}]))
        check("a missing path is reported missing, with the rename caveat",
              x["a"]["worktree_identity"]["resolution"] == "missing" and "renamed" in x["a"]["uncertainty"][0], x)
        if os.geteuid() != 0:
            locked = wtb / "locked"
            (locked / "inner").mkdir(parents=True)
            locked.chmod(0)
            try:
                x = by(S([{"id": "a", "host": "dev", "worktree": str(locked / "inner")}]))
                check("an inaccessible path is reported inaccessible, not missing and not resolved",
                      x["a"]["worktree_identity"]["resolution"] == "inaccessible", x)
            finally:
                locked.chmod(0o755)
        # a worktree moved by git: the old registration's path is gone; the new one is live
        (wtb / "moved-parent").mkdir()
        mv = wtb / "moved-parent" / "linked"
        sh(r, "worktree", "move", str(lw), str(mv))
        x = by(S([{"id": "old", "host": "dev", "worktree": str(lw)}, {"id": "new", "host": "dev", "worktree": str(mv)}]))
        check("a renamed worktree is a POSSIBLE conflict (old path gone, same name), never a silent 'clean'",
              "possible_conflict" in x["new"] and "conflict" not in x["new"], x)
        x2 = by(S([{"id": "old", "host": "dev", "worktree": str(wtb / "gone-elsewhere" / "different-name")}, {"id": "new", "host": "dev", "worktree": str(mv)}]))
        check("a vanished path with a DIFFERENT name cannot be linked to the moved worktree: stated as uncertainty, not as a conflict",
              "conflict" not in x2["new"] and "possible_conflict" not in x2["new"] and "renamed" in x2["old"]["uncertainty"][0], x2)
        check("...the moved worktree itself is still found at its new path",
              x["new"]["worktree_identity"]["resolution"] == "local-resolved" and "git_dir" in x["new"]["worktree_identity"], x)
        # remote hosts are NEVER resolved against the local filesystem, even when the path exists here
        x = by(S([{"id": "a", "host": "hostb", "worktree": str(r)}, {"id": "b", "host": "hostb", "worktree": str(link)}]))
        check("remote: a symlink spelling is NOT resolved with the local filesystem (no conflict, uncertainty stated)",
              "conflict" not in x["a"] and x["a"]["worktree_identity"]["resolution"] == "remote-unresolved"
              and "no filesystem lookup was made" in x["a"]["uncertainty"][0], x)
        x = by(S([{"id": "a", "host": "hostb", "worktree": str(r)}, {"id": "b", "host": "icn-dev", "worktree": str(r)}]))
        check("identical paths on DIFFERENT hosts are not a conflict", "conflict" not in x["a"] and "conflict" not in x["b"], x)
        x = by(S([{"id": "a", "host": "hostb", "worktree": "~/w"}, {"id": "b", "host": "hostb", "worktree": "/home/u/w"}]))
        check("remote `~/w` vs `/home/u/w` on one host is an UNDETERMINED possible conflict, not 'same' and not silent",
              "possible_conflict" in x["a"] and "conflict" not in x["a"], x)
        x = by(S([{"id": "a", "host": "hostb", "worktree": "~/w"}, {"id": "b", "host": "hostb", "worktree": "/home/u/other"}]))
        check("remote `~/w` vs an unrelated absolute path is not a possible conflict", "possible_conflict" not in x["a"], x)
        x = by(S([{"id": "a", "host": "hostb", "worktree": "w"}, {"id": "b", "host": "hostb", "worktree": "/srv/w"}]))
        check("a relative path is unresolved and may alias an absolute one with the same tail",
              "possible_conflict" in x["a"] and x["a"]["worktree_identity"]["resolution"] == "relative-unresolved", x)
        x = by(S([{"id": "a", "host": "10.0.0.1", "worktree": "/w"}, {"id": "b", "host": "10.0.0.10", "worktree": "/w"}]))
        check("similar addresses (10.0.0.1 / 10.0.0.10) are distinct hosts", "conflict" not in x["a"], x)
        x = by(S([{"id": "a", "host": "icn-dev", "worktree": "/w"}, {"id": "b", "host": "icn-dev2", "worktree": "/w"}]))
        check("similar names (icn-dev / icn-dev2) are distinct hosts", "conflict" not in x["a"], x)
        x = by(S([{"id": "a", "host": "icn-dev", "worktree": "/w"}, {"id": "b", "host": "ICN-DEV.lan.", "worktree": "//w/"}]))
        check("short name vs its FQDN with case, trailing dot and // is a POSSIBLE conflict only",
              "possible_conflict" in x["a"] and "conflict" not in x["a"], x)
        x = by(S([{"id": "a", "worktree": "/w"}, {"id": "b", "worktree": "/w"}]))
        check("both hosts absent and the same path: UNDETERMINED (machine not established), not 'clean' and not 'same'",
              "possible_conflict" in x["a"] and "conflict" not in x["a"], x)
        x = by(S([{"id": "a", "host": "dev", "worktree": "/w"}], here=None))
        check("this_host absent: the session is `registered-host-unknown`, never `registered-local`",
              x["a"]["state"] == "registered-host-unknown", x)
        for hf in ("1.2.3.4.5", "10", "::1", "[::1]"):
            check(f"{hf!r} is IP-like and never matched by name", _m._is_ip(hf), hf)
        check("localhost and 127.0.0.1 are `possible`, never `same` and never `distinct`", _m._host_rel("localhost", "127.0.0.1") == "possible")
        check("an absent host is `unknown`, never `same`", _m._host_rel("", "") == "unknown" and _m._host_rel(None, "x") == "unknown")
        for a_, b_, want in (("::1", "[::1]", "possible"), ("::1", "0:0:0:0:0:0:0:1", "possible"), ("2001:db8::1", "[2001:DB8:0:0:0:0:0:1]", "same"),
                             ("web", "web.prod.example", "possible"), ("web", "web.stg.example", "possible"),
                             ("web.prod.example", "web.stg.example", "distinct"), ("10.0.0.1", "10.0.0.10", "distinct"), ("icn-dev", "icn-dev2", "distinct"),
                             ("H1.", "h1", "same"), ("a", "10", "possible"), ("icn-dev", "10.0.0.1", "possible"), ("ann@icn-dev", "icn-dev", "same")):
            check(f"_host_rel({a_!r}, {b_!r}) == {want}", _m._host_rel(a_, b_) == want, _m._host_rel(a_, b_))
        check("the short-name relation is not transitive: web~prod and web~stg are possible but prod/stg are distinct (no chained conflict)",
              _m._host_rel("web", "web.prod.example") == "possible" and _m._host_rel("web", "web.stg.example") == "possible"
              and _m._host_rel("web.prod.example", "web.stg.example") == "distinct")
        check("_host_eq is STRICT: a DNS name is not the bare name; case and trailing dot are not identity",
              _m._host_eq("H1.", "h1") and not _m._host_eq("h1", "h1.local") and not _m._host_eq("", ""))
        y = by(S([{"id": "a", "host": "h", "worktree": "."}, {"id": "b", "host": "h", "worktree": "."}], here="h"))
        check("two sessions on one host with the same RELATIVE path: possible_conflict, never an established conflict",
              "possible_conflict" in y["a"] and "conflict" not in y["a"], y)
        y = by(S([{"id": "a", "host": "h", "user": "alice", "worktree": "~/x"}, {"id": "b", "host": "h", "user": "bob", "worktree": "~/x"}], here="other"))
        check("`~/x` for two DIFFERENT users on one host: possible_conflict only", "possible_conflict" in y["a"] and "conflict" not in y["a"], y)
        y = by(S([{"id": "a", "host": "h", "worktree": "~/x"}, {"id": "b", "host": "h", "worktree": "~/x"}], here="other"))
        check("`~/x` with no user recorded: possible_conflict only", "possible_conflict" in y["a"] and "conflict" not in y["a"], y)
        y = by(S([{"id": "a", "host": "h", "user": "alice", "worktree": "~/x"}, {"id": "b", "host": "h", "user": "alice", "worktree": "~/x"}], here="other"))
        check("`~/x` for the SAME named user on one host is an established conflict", "conflict" in y["a"], y)
        y = by(S([{"id": "a", "host": "localhost", "worktree": "/srv/app"}, {"id": "b", "host": "127.0.0.1", "worktree": "/srv/app"}], here="other"))
        check("loopback spellings on one path: possible_conflict (they may be one machine), not silence", "possible_conflict" in y["a"] and "conflict" not in y["a"], y)
        y = by(S([{"id": "a", "host": "localhost", "worktree": "/srv/app"}], here="icn-dev"))
        check("a loopback session host is only POSSIBLY this host: registered-host-unknown, not registered-local",
              y["a"]["state"] == "registered-host-unknown", y)
        y = by(S([{"id": "a", "host": "h", "worktree": "/tmp/a\u0000b"}], here="h"))
        check("a worktree containing a NUL byte is `invalid`, not a crash", y["a"]["worktree_identity"]["resolution"] == "invalid", y)
    finally:
        if old_home is None:
            os.environ.pop("HOME", None)
        else:
            os.environ["HOME"] = old_home

print()
print("--- identity record: supplied path, resolved path and canonical git identity; no credentials ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    sh(r, "remote", "add", "origin", "https://user:S3cr3tX@example.invalid/o/r.git")
    f = Path(td) / "id.json"
    rc, o = tool("identity", "snapshot", "--repo", str(r), "--out", str(f), "--session", "s", "--scope", "x", "--owner", "me",
                 "--evidence", "e", "--state", "active")
    rec = json.loads(f.read_text()) if f.exists() else {}
    check("the identity snapshot records supplied, resolved and canonical git identity",
          rc == 0 and rec.get("worktree") and rec.get("worktree_resolved") and rec.get("git_dir") and rec.get("git_common_dir"), o)
    check("...and never the credential", "S3cr3tX" not in f.read_text(), "leaked")
    rc, o = tool("identity", "check", str(f))
    check("a clean identity record is VALID", rc == 0 and "canonical git worktree" in o, o)
    rec["repository"] = "https://user:S3cr3tX@example.invalid/o/r.git"
    f.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(f))
    check("a record that contains a credential is INVALID (rc 5), whoever wrote it", rc == 5 and "embedded credentials" in o, o)
    check("...without echoing the credential", "S3cr3tX" not in o, o)
    rec["repository"] = "local:x"
    rec["host"] = socket_name = __import__("socket").gethostname().upper() + ".lan"
    f.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(f))
    check("the recorded host is compared STRICTLY (case and a trailing dot only): a DNS-suffixed name is a different host (rc 4)", rc == 5 and "different host" in o, o)
    rec["host"] = __import__("socket").gethostname().upper() + "."
    f.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(f))
    check("...and the same name with other case and a trailing dot is accepted", rc == 0, o)
    rec["host"] = "https://u:S3cr3tX@h"
    f.write_text(json.dumps(rec))
    rc, o = tool("identity", "check", str(f))
    check("a credential-bearing HOST field is rejected without being echoed", rc == 5 and "S3cr3tX" not in o, o)
    f.write_text("[]")
    rc, o = tool("identity", "check", str(f))
    check("a non-object identity record is rc 2, never a traceback", rc == 2 and "Traceback" not in o, o)
for u, want in [("https://h/p\nhttps://u:S3cr3tX@h/q", "https://h/p https://<userinfo-redacted>@h/q"),
                ("https://h/p https://u:S3cr3tX@h/q", "https://h/p https://<userinfo-redacted>@h/q"),
                ("https://tok/en@h/p", "https://<userinfo-redacted>@h/p"), ("https://h:S3cr3tX/p", "https://<userinfo-redacted>/p"),
                ("https://tok@h/p", "https://<userinfo-redacted>@h/p"), ("ssh://git@h:22/o/r.git", "ssh://<userinfo-redacted>@h:22/o/r.git"),
                ("git@h:o/r.git", "<userinfo-redacted>@h:o/r.git"), ("https://u:a#b?c/d@h/z", "https://<userinfo-redacted>@h/z"),
                ("https://[::1]:8080/x", "https://[::1]:8080/x"), ("HTTPS://U:S3cr3tX@H/p", "HTTPS://<userinfo-redacted>@H/p"),
                ("local:icn", "local:icn"), ("", ""), (None, "")]:
    got = _m.redact_url(u)
    check(f"redact_url({u!r}) = {want!r}, no secret, idempotent", got == want and "S3cr3tX" not in got and _m.redact_url(got) == got, got)

print()
print("--- config coverage: verified current / verified changed / missing evidence / partial / unknown ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "CLAUDE.md").write_text("see @docs/extra.md and @.env and @missing.md and mail a@b.c\n")
    (r / "docs").mkdir()
    (r / "docs/extra.md").write_text("extra v1\n")
    (r / ".env").write_text("TOKEN=SYNTHETIC-NOT-READ\n")
    (r / "plain.md").write_text("PLAIN-CONTENT\n")
    os.symlink("plain.md", r / ".env.link")          # sensitive SPELLING, ordinary target
    os.symlink(".env", r / "notes-link.md")          # ordinary spelling, sensitive TARGET
    (r / "CLAUDE.md").write_text((r / "CLAUDE.md").read_text() + "also @.env.link and @notes-link.md\n")
    sh(r, "add", "-A", "-f"); sh(r, "commit", "-q", "-m", "c")
    settings = Path(td) / "fake-settings.json"
    settings.write_text('{"synthetic": "SETTINGS-CONTENT-NOT-READ"}')
    cf = Path(td) / "cfg.json"
    rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude", "--stat-surface", f"settings={settings}")
    snap = cf.read_text()
    check("snapshot succeeds with an opt-in stat-only surface", rc == 0, o)
    check("neither the .env content nor the settings content is in the record (never read)",
          "SYNTHETIC-NOT-READ" not in snap and "SETTINGS-CONTENT-NOT-READ" not in snap)
    rec = json.loads(snap)
    check("a sensitive-looking SPELLING is skipped even when its target is an ordinary file (never opened on the name's say-so)",
          rec["imports"].get(str(r / ".env.link")) == "skipped-sensitive", rec["imports"])
    check("an ordinary spelling whose TARGET is a sensitive file is skipped too (the resolved name is checked)",
          rec["imports"].get(str(r / "notes-link.md")) == "skipped-sensitive", rec["imports"])
    check("@docs/extra.md is hashed, @.env is skipped-sensitive, @missing.md is missing, an email is not an import",
          rec["imports"].get(str(r / "docs/extra.md")) not in (None, "missing", "skipped-sensitive")
          and rec["imports"].get(str(r / ".env")) == "skipped-sensitive" and rec["imports"].get(str(r / "missing.md")) == "missing"
          and not any("b.c" in k for k in rec["imports"]), rec["imports"])
    check("surfaces: settings is stat-only; mcp and hook-wiring are not-observed; imports are covered",
          rec["surfaces"]["settings"] == "stat-only" and rec["surfaces"]["mcp"] == "not-observed" and rec["surfaces"]["imports"] == "partial", rec["surfaces"])
    check("imports is PARTIAL (not covered) because one import was a sensitive name that was never opened; `--require imports` is therefore MISSING-REQUIRED-EVIDENCE",
          tool("config", "check", str(cf), "--require", "imports")[0] == 6)
    rc, o = tool("config", "check", str(cf))
    check("DEFAULT verdict for an unchanged checkout is PARTIAL (rc 11), naming what it says nothing about",
          rc == 11 and o.startswith("PARTIAL") and "mcp (not-observed)" in o and "settings (stat-only)" in o and "CURRENT" not in o, o)
    rc, o = tool("config", "check", str(cf), "--require", "mcp")
    check("a required surface that is not covered is MISSING-REQUIRED-EVIDENCE (rc 6)", rc == 6 and "MISSING-REQUIRED-EVIDENCE" in o, o)
    rc, o = tool("config", "check", str(cf), "--require", "instruction-files", "--require", "registries", "--declared-scope-covered-only")
    check("with the scope declared and the required surfaces covered: VERIFIED-CURRENT-WITHIN-DECLARED-SCOPE (rc 0)",
          rc == 0 and "WITHIN-DECLARED-SCOPE" in o and "not covered:" in o, o)
    (r / "docs/extra.md").write_text("extra v2\n")
    rc, o = tool("config", "check", str(cf))
    check("an edit to an @-imported file is VERIFIED-CHANGED (rc 3)", rc == 3 and "VERIFIED-CHANGED" in o and "import" in o, o)
    (r / "docs/extra.md").write_text("extra v1\n")
    settings.write_text('{"synthetic": "a different and longer value"}')
    rc, o = tool("config", "check", str(cf))
    check("a change to a stat-only surface is VERIFIED-CHANGED (rc 3) by metadata alone", rc == 3 and "settings" in o, o)
    settings.write_text('{"synthetic": "SETTINGS-CONTENT-NOT-READ"}')
    if os.geteuid() != 0:
        settings.chmod(0)
        rc2, o2 = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "cfg2.json"), "--provider", "claude",
                       "--stat-surface", f"settings={settings}")
        st2 = json.loads((Path(td) / "cfg2.json").read_text())["stat_surfaces"].get("settings", {})
        check("stat-only really never opens the file: an unreadable (mode 000) settings file still snapshots AND its size is recorded (a read would have failed)",
              rc2 == 0 and st2.get("exists") is True and st2.get("size", -1) > 0 and "error" not in st2, (o2, st2))
        settings.chmod(0o644)
    rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "pristine.json"), "--provider", "claude")
    pr = json.loads((Path(td) / "pristine.json").read_text())
    pr["generation"] = "0" * 16
    (Path(td) / "pristine-gen.json").write_text(json.dumps(pr))
    rc, o = tool("config", "check", str(Path(td) / "pristine-gen.json"))
    check("with nothing else changed, a tampered recorded generation alone is VERIFIED-CHANGED (rc 3) and says so",
          rc == 3 and "generation" in o, o)
    pr["generation"] = json.loads((Path(td) / "pristine.json").read_text())["generation"]
    (Path(td) / "pristine-ok.json").write_text(json.dumps(pr))
    rc, o = tool("config", "check", str(Path(td) / "pristine-ok.json"))
    check("...and the untampered pristine snapshot is not VERIFIED-CHANGED (control)", rc != 3, o)
    d = json.loads(cf.read_text())
    d["generation"] = "0" * 16
    cf2 = Path(td) / "gen.json"
    cf2.write_text(json.dumps(d))
    rc, o = tool("config", "check", str(cf2))
    check("a recorded generation that no longer matches is VERIFIED-CHANGED, not silently ignored", rc == 3, o)
    for bad, why in (([], "an array"), (None, "null"), (5, "a number"), ("x", "a string")):
        cf2.write_text(json.dumps(bad))
        rc, o = tool("config", "check", str(cf2))
        check(f"config check on {why} is rc 2 with a message, never a traceback", rc == 2 and "Traceback" not in o, o)
    for wt in ("", ".", "relative/path"):
        d = json.loads(cf.read_text()); d["worktree"] = wt
        cf2.write_text(json.dumps(d))
        rc, o = tool("config", "check", str(cf2), cwd=r)
        check(f"a recorded worktree {wt!r} is rc 2 (never read as the caller's checkout)", rc == 2 and "absolute" in o, o)
    if os.geteuid() != 0:
        (r / "CLAUDE.local.md").write_text("local\n")
        (r / "CLAUDE.local.md").chmod(0)
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "cfg3.json"), "--provider", "claude")
        check("an unreadable instruction file does not crash the snapshot", rc == 0 and "Traceback" not in o, o)
        rc, o = tool("config", "check", str(Path(td) / "cfg3.json"))
        check("UNREADABLE on both sides is UNKNOWN (rc 6), never CURRENT/PARTIAL", rc == 6 and "UNKNOWN" in o, o)
        (r / "CLAUDE.local.md").chmod(0o644)
        rc, o = tool("config", "check", str(Path(td) / "cfg3.json"))
        check("once readable, a file that was unreadable at snapshot is still not 'current' (sameness cannot be shown)", rc in (3, 6), o)
        (r / "CLAUDE.local.md").chmod(0o644)
        (r / ".claude").mkdir(exist_ok=True)
        (r / ".gitignore").write_text(".claude/CLAUDE.local.md\nCLAUDE.local.md\n")
        (r / ".claude/CLAUDE.local.md").write_text("one\n")
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "cfgL.json"), "--provider", "claude")
        (r / ".claude/CLAUDE.local.md").write_text("two\n")
        rc, o = tool("config", "check", str(Path(td) / "cfgL.json"))
        check("a gitignored .claude/CLAUDE.local.md is covered too (an edit is VERIFIED-CHANGED, rc 3)", rc == 3 and ".claude/CLAUDE.local.md" in o, o)
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "cfg4.json"), "--provider", "claude", "--user-file", str(r / "nonexistent.md"))
        check("a --user-file that does not exist is recorded as absent, not a crash", rc == 0, o)
        (r / "CLAUDE.md").chmod(0)
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "cfg5.json"), "--provider", "claude")
        check("an unreadable CLAUDE.md does not crash the snapshot", rc == 0 and "Traceback" not in o, o)
        (r / "CLAUDE.md").chmod(0o644)
    rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "x.json"), "--provider", "claude", "--stat-surface", "bogus=/x")
    check("--stat-surface only accepts the named unobserved surfaces", rc == 2, o)

print()
print("--- sensitive files are never OPENED (audit hook), trees, hostile input, relative worktrees ---")
AUDIT = (
    "import sys, runpy, json, os\n"
    "log = open(os.environ['AUDIT_LOG'], 'a')\n"
    "def hook(ev, args):\n"
    "    if ev == 'open' and isinstance(args[0], (str, bytes)):\n"
    "        log.write(os.fsdecode(args[0]) + '\\n'); log.flush()\n"
    "sys.addaudithook(hook)\n"
    "sys.argv = sys.argv[1:]\n"
    "runpy.run_path(sys.argv[0], run_name='__main__')\n")


def audited(td, *args):
    """Run the tool with every open() recorded; return (rc, output, set of opened paths)."""
    lg = Path(td) / "audit.log"
    lg.write_text("")
    h = Path(td) / "audit_run.py"
    h.write_text(AUDIT)
    env = {**os.environ, "AUDIT_LOG": str(lg)}
    pr = subprocess.run([sys.executable, "-I", str(h), str(TOOL), *args], capture_output=True, text=True, env=env, stdin=subprocess.DEVNULL, timeout=120)
    return pr.returncode, pr.stdout + pr.stderr, set(lg.read_text().split("\n"))


with tempfile.TemporaryDirectory() as td:
    home = Path(td) / "home"
    home.mkdir()
    for n in (".netrc", ".npmrc"):
        (home / n).write_text("SYNTHETIC-NOT-READ\n")
    (home / ".ssh").mkdir()
    (home / ".ssh/id_rsa").write_text("SYNTHETIC-NOT-READ\n")
    (home / ".icn").mkdir()
    (home / ".icn/identity.json").write_text("SYNTHETIC-NOT-READ\n")
    r = repo(td)
    (r / ".claude/hooks").mkdir(parents=True, exist_ok=True)
    (r / ".claude/hooks/db_password.sh").write_text("SYNTHETIC-NOT-READ\n")
    (r / ".claude/hooks/ok.sh").write_text("echo ok\n")
    (r / ".claude/skills/x").mkdir(parents=True, exist_ok=True)
    (r / ".claude/skills/x/credentials.json").write_text("SYNTHETIC-NOT-READ\n")
    os.symlink(home / ".ssh/id_rsa", r / "CLAUDE.local.md")
    (r / ".gitignore").write_text("CLAUDE.local.md\n")
    (r / "CLAUDE.md").write_text("@" + str(home / ".netrc") + " @" + str(home / ".npmrc") + " @" + str(home / ".icn/identity.json") + " @~/.ssh/id_rsa\n")
    sh(r, "add", "-A", "-f"); sh(r, "commit", "-q", "-m", "c")
    old_home = os.environ.get("HOME")
    os.environ["HOME"] = str(home)
    try:
        cfx = Path(td) / "cfg.json"
        rc, o, opened = audited(td, "config", "snapshot", "--repo", str(r), "--out", str(cfx), "--provider", "claude",
                                "--user-file", str(home / ".ssh/id_rsa"), "--user-file", str(home / ".netrc"))
        bad = sorted(x for x in opened if x and any(s in x for s in ("db_password", "credentials.json", ".netrc", ".npmrc", "id_rsa", "identity.json", "CLAUDE.local.md")))
        check("snapshot never OPENS a sensitive-looking file (tree files, symlinked instruction files, --user-file, imports: .netrc .npmrc id_rsa .icn)", rc == 0 and not bad, (rc, o[:200], bad))
        snap = cfx.read_text()
        check("none of their content is in the record", "SYNTHETIC-NOT-READ" not in snap)
        rec = json.loads(snap)
        check("the skipped tree files are NAMED in the record and the hooks/prompt-trees surfaces are PARTIAL",
              any("db_password" in s for s in rec["skipped_sensitive"]) and rec["surfaces"]["hook-scripts"] == "partial" and rec["surfaces"]["prompt-trees"] == "partial", rec)
        rc, o, opened = audited(td, "config", "check", str(cfx))
        bad = sorted(x for x in opened if x and any(s in x for s in ("db_password", "credentials.json", ".netrc", ".npmrc", "id_rsa", "identity.json")))
        check("config check never opens them either", rc == 11 and not bad, (rc, o[:200], bad))
        forged = dict(rec, user_files={str(r / ".env"): "abc"})
        (r / ".env").write_text("SYNTHETIC-NOT-READ\n")
        (Path(td) / "forged.json").write_text(json.dumps(forged))
        rc, o, opened = audited(td, "config", "check", str(Path(td) / "forged.json"))
        check("a record that NAMES a sensitive file in user_files does not make check open it", str(r / ".env") not in opened, (rc, o[:200]))
        (Path(td) / "badsp.json").write_text(json.dumps(dict(rec, stat_paths={"settings": "/tmp/a\u0000b"})))
        rc, o = tool("config", "check", str(Path(td) / "badsp.json"))
        check("a NUL byte in stat_paths is rc 2, not a ValueError traceback", rc == 2 and "Traceback" not in o, o)
        (Path(td) / "badsp2.json").write_text(json.dumps(dict(rec, stat_paths={"settings": 5})))
        rc, o = tool("config", "check", str(Path(td) / "badsp2.json"))
        check("a non-string stat path is rc 2, not a TypeError traceback", rc == 2 and "Traceback" not in o, o)
        gone = dict(rec, worktree=str(Path(td) / "no-such-dir"))
        (Path(td) / "gone.json").write_text(json.dumps(gone))
        rc, o = tool("config", "check", str(Path(td) / "gone.json"))
        check("a recorded worktree that no longer exists is UNKNOWN (rc 6), not VERIFIED-CHANGED", rc == 6 and "UNKNOWN" in o and "VERIFIED-CHANGED" not in o, o)
        (r / "CLAUDE.md").write_text("see @" + "a" * 5000 + ".md and @locked/x.md\n")
        (r / "locked").mkdir(exist_ok=True)
        (r / "locked/x.md").write_text("x\n")
        (r / "locked").chmod(0)
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "hostile.json"), "--provider", "claude")
        (r / "locked").chmod(0o755)
        check("an over-long or permission-denied @import is recorded, never a traceback", rc == 0 and "Traceback" not in o, o)
        chain = ["see @c1.md\n"] + [f"@c{i + 1}.md\n" for i in range(1, 9)] + ["end\n"]
        (r / "CLAUDE.md").write_text(chain[0])
        for i in range(1, 10):
            (r / f"c{i}.md").write_text(chain[i] if i < len(chain) else "end\n")
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "chain.json"), "--provider", "claude")
        ch = json.loads((Path(td) / "chain.json").read_text())
        check("a 9-link import chain hits the depth bound: recorded as truncated and the imports surface is PARTIAL (not silently shortened)",
              ch["imports"].get("(truncated)") == "depth-limit" and ch["surfaces"]["imports"] == "partial", ch["imports"])
    finally:
        if old_home is None:
            os.environ.pop("HOME", None)
        else:
            os.environ["HOME"] = old_home

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / ".claude/hooks").mkdir(parents=True, exist_ok=True)
    (r / ".claude/hooks/pre.sh").write_text("echo a\n")
    sh(r, "add", "-A", "-f"); sh(r, "commit", "-q", "-m", "c")
    cf = Path(td) / "t.json"
    if os.geteuid() != 0:
        (r / ".claude/hooks/pre.sh").chmod(0)
        tool("config", "snapshot", "--repo", str(r), "--out", str(cf), "--provider", "claude")
        rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
        check("an UNREADABLE file inside a tree on both sides is UNKNOWN (rc 6), never CURRENT", rc == 6 and "VERIFIED-CURRENT" not in o, o)
        (r / ".claude/hooks/pre.sh").chmod(0o755)
        (r / ".claude/hooks/pre.sh").write_text("EVIL\n")
        (r / ".claude/hooks/pre.sh").chmod(0)
        rc, o = tool("config", "check", str(cf), "--declared-scope-covered-only")
        check("...and still UNKNOWN after the unreadable file's content changed (sameness cannot be shown)", rc == 6 and "VERIFIED-CURRENT" not in o, o)
        (r / ".claude/hooks/pre.sh").chmod(0o755)
    for kind, mk in (("frame", lambda: ["frame", "snapshot", "--repo", str(r), "--out", str(Path(td) / "fr.json")]),):
        tool(*mk())
    fr = json.loads((Path(td) / "fr.json").read_text())
    for bad in ("", ".", "relative/dir"):
        (Path(td) / "frb.json").write_text(json.dumps(dict(fr, worktree=bad)))
        rc, o = tool("frame", "check", str(Path(td) / "frb.json"), cwd=r)
        check(f"frame check with recorded worktree {bad!r} run FROM INSIDE a checkout is rc 2, never VALID", rc == 2 and "VALID" not in o, o)
    for br in ("master", "main"):
        sh(r, "config", f"branch.{br}.pushRemote", "https://u:S3cr3tX@h.example/o/r.git")
    rc, o = tool("frame", "snapshot", "--repo", str(r), "--out", str(Path(td) / "fr2.json"))
    check("frame snapshot redacts a credential in branch.*.pushRemote (push_guard)", "S3cr3tX" not in (Path(td) / "fr2.json").read_text(), o)

for u, want in [("https://u@h:S3cr3tX/p", "https://<userinfo-redacted>/p"), ("https://[::1]:S3cr3tX/p", "https://<userinfo-redacted>/p"),
                ("https://user:12 34@host/p", "https://<userinfo-redacted>@host/p"), ("https://[::1]:8443/p", "https://[::1]:8443/p"),
                ("https://[::1]/p", "https://[::1]/p"), (b"https://u:S3cr3tX@h/p", "https://<userinfo-redacted>@h/p")]:
    got = _m.redact_url(u)
    check(f"redact_url({u!r}) = {want!r}, no secret, idempotent", got == want and "S3cr3tX" not in got and _m.redact_url(got) == got, got)
with tempfile.TemporaryDirectory() as td:
    nf = Path(td) / "nan.json"
    nf.write_text('{"this_host": "h", "now": NaN, "sessions": []}')
    rc, o = tool("session-state", str(nf))
    check("a NaN `now` is rejected (it would make every session live), rc 2", rc == 2 and "finite" in o, o)
    nf.write_text(json.dumps({"this_host": "h", "now": 1, "sessions": [{"id": "a", "host": "h", "worktree": "/tmp/a\u0000b", "registration": "ok", "last_seen": 1}]}))
    rc, o = tool("session-state", str(nf))
    check("a NUL byte in a session worktree is reported as invalid (rc 0, resolution invalid), never a traceback", rc == 0 and "invalid" in o and "Traceback" not in o, o)

print("--- remaining checks reject a relative worktree; import bounds ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    rv = Path(td) / "rv2.json"
    tool("review", "bind", "--repo", str(r), "--out", str(rv), "--reviewer", "agent-b", "--author", "agent-a")
    d = json.loads(rv.read_text())
    for bad in ("", ".", "rel"):
        (Path(td) / "rvb.json").write_text(json.dumps(dict(d, worktree=bad)))
        rc, o = tool("review", "check", str(Path(td) / "rvb.json"), cwd=r)
        check(f"review check with recorded worktree {bad!r} from INSIDE a checkout is rc 2, never VALID", rc == 2 and "VALID" not in o, o)
    out = Path(td) / "recs"
    rc, o, rec = run_record(r, out, sys.executable, "-c", "print('x')")
    recf = sorted(out.glob("t1.*.json"))[-1]
    for bad in ("", ".", "rel"):
        (Path(td) / "rcb.json").write_text(json.dumps(dict(rec, worktree=bad)))
        rc, o = tool("record", "check", str(Path(td) / "rcb.json"), cwd=r)
        check(f"record check with recorded worktree {bad!r} from INSIDE a checkout is rc 2, never VALID", rc == 2 and "VALID" not in o, o)
    (r / "CLAUDE.md").write_text("see @/etc/hostname and " + " ".join(f"@m{i}.md" for i in range(160)) + "\n")
    for i in range(160):
        (r / f"m{i}.md").write_text("x\n")
    tool("config", "snapshot", "--repo", str(r), "--out", str(Path(td) / "lim.json"), "--provider", "claude")
    lim = json.loads((Path(td) / "lim.json").read_text())
    check("an @import outside the checkout and the home directory is recorded skipped-outside-root and makes the imports surface PARTIAL",
          lim["imports"].get("/etc/hostname") == "skipped-outside-root" and lim["surfaces"]["imports"] == "partial", lim["imports"].get("/etc/hostname"))
    check("more imports than the count bound: truncation is recorded as count-limit, not silently dropped",
          lim["imports"].get("(truncated)") == "count-limit" and len(lim["imports"]) <= 130, (lim["imports"].get("(truncated)"), len(lim["imports"])))

print("--- lifecycle: each claim needs its own evidence ---")
def life(ev):
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "l.json"
        p.write_text(json.dumps(ev))
        rc, o = tool("lifecycle", str(p))
        return rc, json.loads(o)
rc, d = life({"change_exists": True, "record_accepted_for_head": True, "claims": ["locally_tested"]})
check("locally tested is supported by an accepted record", rc == 0 and d["highest_supported"] == "locally_tested")
rc, d = life({"change_exists": True, "record_accepted_for_head": True, "claims": ["locally_tested", "published"]})
check("'published' without a matching remote head is unsupported (rc 9)", rc == 9 and d["unsupported_claims"] == ["published"])
rc, d = life({"change_exists": True, "record_accepted_for_head": True, "review_independent_for_head": False,
              "remote_head_equals_local": True, "required_checks_pass_on_head": True, "claims": ["remote_ci_qualified"]})
check("a skipped step blocks every later state even when later evidence exists",
      rc == 9 and d["highest_supported"] == "locally_tested")
full = {k: True for k in ["change_exists", "record_accepted_for_head", "review_independent_for_head",
        "remote_head_equals_local", "required_checks_pass_on_head", "icn_merge_pr_ready", "merged_on_default_branch"]}
rc, d = life({**full, "claims": ["merged", "deployed"]})
check("scenario R: merged is not deployed; no deployment identity -> 'deployed' unsupported",
      rc == 9 and d["highest_supported"] == "merged" and d["unsupported_claims"] == ["deployed"])
rc, d = life({**full, "deployment_identity_matches_commit": True, "claims": ["deployed"]})
check("with a deployment identity matching the commit, deployed is supported", rc == 0)
rc, d = life({"change_exists": True, "claims": ["shipped"]})
check("an unknown claim is never supported", rc == 9)

print()
print("--- seal: an incomplete seal is not a seal ---")
with tempfile.TemporaryDirectory() as td:
    d = Path(td) / "ev"
    (d / "sub/deeper").mkdir(parents=True)
    (d / "a.txt").write_text("a\n")
    (d / "sub/SEAL.sha256").write_text("a nested file that shares the manifest's NAME\n")
    (d / "sub/deeper/b.txt").write_text("b\n")
    rc, o = tool("seal", "create", str(d))
    check("seal covers nested files, including one with the manifest's own name", rc == 0 and "files=3" in o, o)
    rc, o = tool("seal", "verify", str(d))
    check("a fresh seal verifies", rc == 0 and "SEAL OK: files=3" in o, o)
    (d / "sub/deeper/b.txt").write_text("tampered\n")
    rc, o = tool("seal", "verify", str(d))
    check("scenario K: a changed nested file breaks the seal (rc 10)", rc == 10 and "changed: sub/deeper/b.txt" in o, o)
    (d / "sub/deeper/b.txt").write_text("b\n")
    (d / "late.log").write_text("added after sealing\n")
    rc, o = tool("seal", "verify", str(d))
    check("scenario K: a file added after sealing is reported as not sealed", rc == 10 and "extra (not sealed): late.log" in o, o)
    (d / "late.log").unlink()
    (d / "a.txt").unlink()
    rc, o = tool("seal", "verify", str(d))
    check("scenario K: a sealed file that vanished is reported", rc == 10 and "missing: a.txt" in o, o)
    (d / "a.txt").write_text("a\n")
    ml = (d / "SEAL.sha256").read_text().splitlines()
    (d / "SEAL.sha256").write_text("\n".join(ml[:-1]) + "\n")
    rc, o = tool("seal", "verify", str(d))
    check("scenario K: a truncated manifest (count no longer matches) is not a seal", rc == 10, o)
    tool("seal", "create", str(d))                      # a fresh, correct seal over the restored tree
    mf = d / "SEAL.sha256"
    mf.write_text(mf.read_text().replace("# files=3", "# files=7", 1))   # same entries, wrong declared count
    rc, o = tool("seal", "verify", str(d))
    check("a manifest whose declared count disagrees with its entries is not a seal", rc == 10 and "manifest count" in o, o)
    bare = Path(td) / "bare"
    bare.mkdir()
    (bare / "x").write_text("x\n")
    rc, o = tool("seal", "verify", str(bare))
    check("a directory with no manifest is NOT SEALED", rc == 10 and "no manifest" in o, o)
    rc, o = tool("seal", "verify", str(d / "sub"))
    check("a manifest-named file with no file count is not accepted as a seal", rc == 10 and "no file count" in o, o)
    os.symlink("/etc/hostname", d / "link")
    rc, o = tool("seal", "create", str(d))
    check("a directory containing a symlink refuses to be sealed", rc == 10 and "symlink" in o, o)

print()
print("--- regressions: gaps in earlier checks ---")
rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass", head=None)]})
check("a pass with no head bound to it is PASS_UNBOUND (rc 15), not PASS_ALL", rc == 15 and d["verdict"] == "PASS_UNBOUND", str(d))
rc, d = ci({"default_branch": "main", "base": "main", "required": ["fmt"], "checks": [chk("fmt", "pass")]})
check("no PR head at all is PASS_UNBOUND too", rc == 15)
rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "fail"), chk("fmt", "pass")]})
check("two runs of one check: the WORST decides, not the last listed", rc == 13 and d["verdict"] == "FAIL")
rc, d = ci({**base, "required": ["fmt"], "checks": [chk("fmt", "pass"), chk("fmt", "skipping")]})
check("a skipped re-run beside a pass is NOT_QUALIFIED", rc == 11)
with tempfile.TemporaryDirectory() as td:
    p = Path(td) / "l.json"
    p.write_text(json.dumps([chk("fmt", "pass")]))
    rc, o = tool("ci-classify", str(p))
    check("gh's bare list shape is accepted and, with no required set, is UNKNOWN (rc 14)", rc == 14, o)

def own2(a, b):
    return own([{"id": "a", "agent": "x", "worktree": "/w", "paths": [a]},
                {"id": "b", "agent": "y", "worktree": "/w", "paths": [b]}])[0]
check("a directory and a glob beneath it overlap", own2("src/foo", "src/foo/**") == 8)
check("a directory and a single-star glob inside it overlap", own2("src", "src/*.rs") == 8)
check("./src and src are the same path", own2("./src", "src") == 8)
check("the same overlaps are found with the glob listed first", own2("src/foo/**", "src/foo") == 8
      and own2("src/*.rs", "src") == 8 and own2("src/foobar/**", "src/foo") == 0)
check("a sibling glob does not overlap", own2("src/foo", "src/foobar/**") == 0)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    (r / "src").mkdir()
    (r / "allowed").mkdir()
    (r / "src/a.rs").write_text("x\n")
    sh(r, "add", "-A")
    sh(r, "commit", "-q", "-m", "files")
    sh(r, "mv", "src/a.rs", "allowed/a.rs")
    rc, o = tool("scope", "--repo", str(r), "--allow", "allowed/**")
    check("a staged rename out of an unallowed path reports the deleted source", rc == 7 and "src/a.rs" in o, o)

with tempfile.TemporaryDirectory() as td:
    p = Path(td) / "s.json"
    p.write_text(json.dumps({"this_host": "dev", "sessions": [{"id": "a", "host": "dev", "registration": "ok", "last_seen": 1}]}))
    rc, o = tool("session-state", str(p))
    check("session-state without `now` refuses rather than skipping staleness", rc != 0 and "needs `now`" in o, o)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    rv = Path(td) / "rv.json"
    tool("review", "bind", "--repo", str(r), "--out", str(rv), "--reviewer", "Agent-A", "--author", "agent-a ")
    rc, o = tool("review", "check", str(rv))
    check("reviewer/author names that differ only in case or spacing are not independent", rc == 5, o)

with tempfile.TemporaryDirectory() as td:
    r = repo(td)
    big = r / "big.bin"
    big.write_bytes(b"A" * (6 * 1024 * 1024))
    f = Path(td) / "f.json"
    snapshot(r, f)
    big.write_bytes(b"B" * (6 * 1024 * 1024))
    rc, o = tool("frame", "check", str(f))
    check("a large untracked file replaced by different same-size content is STALE", rc == 3, o)
    (r / ".git" / "index").write_bytes(b"garbage, not an index")
    rc, o = tool("frame", "check", str(f))
    check("when `git diff` itself fails the tool refuses instead of calling the tree clean", rc not in (0, 3) , o)
    broken = Path(td) / "notrepo"
    broken.mkdir()
    rc, o = tool("frame", "snapshot", "--repo", str(broken), "--out", str(Path(td) / "x.json"))
    check("snapshotting a non-repository fails instead of fingerprinting nothing", rc != 0, o)

with tempfile.TemporaryDirectory() as td:
    d = Path(td) / "ev"
    d.mkdir()
    rc, o = tool("seal", "create", str(d))
    rc2, o2 = tool("seal", "verify", str(d))
    (d / "SEAL.sha256").write_text("# files=0\n")          # as an earlier version of the tool wrote it
    rc3, o3 = tool("seal", "verify", str(d))
    check("a directory without files is not evidence: it cannot be sealed, and a seal over nothing does not verify", (rc, rc2, rc3) == (10, 10, 10) and "no files" in o and "no files" in o3, o + o2 + o3)
    (d / "a").write_text("a\n")
    rc, o = tool("seal", "create", str(d), "--manifest", "../escape.sha")
    check("a manifest path that leaves the sealed directory is refused", rc == 10 and not (Path(td) / "escape.sha").exists(), o)

print()
print("--- record assurance: what `record check` proves, and which tampering only an independent digest can catch ---")
import hashlib
import shutil


def digest_of(rec: dict) -> str:       # the algorithm is public and trivial: that is why self_digest is not authenticity
    body = {k: v for k, v in rec.items() if k != "self_digest"}
    return hashlib.sha256(json.dumps(body, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


def rewrite(path: Path, mutate, redigest: bool = False) -> dict:
    rec = json.loads(path.read_text())
    mutate(rec)
    if redigest and "self_digest" in rec:
        rec["self_digest"] = digest_of(rec)
    path.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")
    return rec


def fresh(td: str, script: str, *extra: str):
    r = repo(td)
    out = Path(td) / "ev"
    rc, o, rec = run_record(r, out, sys.executable, "-c", script, *extra)
    f = sorted(out.glob("t1.*.json"))[-1]
    return r, out, f, rec, hashlib.sha256(f.read_bytes()).hexdigest(), o


with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    check("record run prints the record's own sha256 so it can be retained elsewhere", good in o and "keep this" in o, o)
    rc, o = tool("record", "check", str(f))
    check("untouched: VALID at assurance level 2, integrity explicitly NOT verified",
          rc == 0 and "VALID" in o and "level 2 of 5" in o and "integrity: NOT verified" in o and "not authenticated" in o and "not reproduced" in o, o)
    check("level 2 is described as internal consistency, never as proof of authenticity", "authentic" not in o.replace("not authenticated", "").lower(), o)
    rc, o = tool("record", "check", str(f), "--require-assurance", "3")
    check("MISSING independent evidence: --require-assurance 3 is rc 6 (MISSING-REQUIRED-EVIDENCE)", rc == 6 and "MISSING-REQUIRED-EVIDENCE" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", good)
    check("a valid, independently verified record: level 3, rc 0", rc == 0 and "level 3 of 5" in o and "VERIFIED against the digest you supplied" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", "0" * 64)
    check("INCORRECT independent evidence: INTEGRITY-MISMATCH, rc 10", rc == 10 and "INTEGRITY-MISMATCH" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", good, "--require-assurance", "3")
    check("--require-assurance 3 is satisfied by a matching digest", rc == 0, o)

with tempfile.TemporaryDirectory() as td:
    # records outlive the rule that judged them; the flag is quoted here in full because records already written hold this very text
    flag = "pipeline-without-pipefail: the exit status may be the last stage's, masking an earlier failure (run the command directly, or set pipefail)"
    r, out = repo(td), Path(td) / "ev"
    rc, o, rec = run_record(r, out, "bash", "-c", "false | true")
    f = sorted(out.glob("t1.*.json"))[-1]
    check("the flag for a pipeline keeps its wording", rec["flags"] == [flag], rec["flags"])
    good = hashlib.sha256(f.read_bytes()).hexdigest()
    rewrite(f, lambda x: x.update(flags=[], accepted=True), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("a record written under a looser rule is rejected, and not called contradictory", rc == 5 and "present rules" in o and "INCONSISTENT" not in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", good)
    check("...and reported as edited when the retained digest says so", rc == 10 and "INTEGRITY-MISMATCH" in o, o)
    rewrite(f, lambda x: x.update(exit_status=3), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("...but a real contradiction next to it is still reported as one", rc == 5 and "INCONSISTENT" in o, o)
    rc, o, rec = run_record(r, out, "bash", "-o", "pipefail", "-c", "echo a | cat")
    f = sorted(out.glob("t1.*.json"))[-1]
    check("setup: the pipeline is accepted", rec["accepted"], rec)
    rewrite(f, lambda x: x.update(flags=[flag], accepted=False), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("a record written under a stricter rule stays not accepted, without a contradiction", rc == 5 and "NOT ACCEPTED when recorded" in o, o)
    rewrite(f, lambda x: x.update(command=["true"]), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("the flag on a command without any pipe is a contradiction", rc == 5 and "INCONSISTENT" in o, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, "import sys; sys.exit(7)")
    check("setup: a failing command is NOT accepted", rec["accepted"] is False and rec["exit_status"] == 7)
    rewrite(f, lambda x: x.update(accepted=True))
    rc, o = tool("record", "check", str(f))
    check("modified ACCEPTANCE only: caught at level 2 (accepted contradicts exit_status), rc 5", rc == 5 and "INCONSISTENT" in o and "contradicts" in o, o)
    rewrite(f, lambda x: x.update(accepted=False))
    rewrite(f, lambda x: x.update(exit_status=0))
    rc, o = tool("record", "check", str(f))
    check("modified EXIT STATUS only: caught at level 2, rc 5", rc == 5 and "INCONSISTENT" in o, o)
    rewrite(f, lambda x: x.update(exit_status=0, accepted=True))
    rc, o = tool("record", "check", str(f))
    check("BOTH fields modified consistently, self_digest NOT recomputed: caught by the record's own digest, rc 5",
          rc == 5 and "self_digest" in o, o)
    rewrite(f, lambda x: x.update(exit_status=0, accepted=True), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("...but a forger who recomputes self_digest PASSES level 2: it states level 2 and that integrity is NOT verified",
          rc == 0 and "level 2 of 5" in o and "integrity: NOT verified" in o, o)
    # isolate the CONSISTENCY rules: with self_digest recomputed, only the recompute-from-evidence checks can object
    rewrite(f, lambda x: x.update(exit_status=7, accepted=True), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("accepted=true over exit_status=7 with the digest recomputed: caught by the acceptance rule alone, rc 5", rc == 5 and "contradicts" in o and "self_digest" not in o, o)
    rewrite(f, lambda x: x.update(accepted=False, flags=["invented-flag: not supported by the log"]), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("a flag the log does not support, digest recomputed: caught by the unsupported-flag rule alone, rc 5", rc == 5 and "does not support" in o and "self_digest" not in o, o)
    rewrite(f, lambda x: x.update(accepted=False, flags=["intended-gate-not-reached: forged"]), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("a /2 record claiming a legacy-only flag the log does not support is caught (the legacy allowance never applies to /2), rc 5", rc == 5 and "does not support" in o, o)
    rewrite(f, lambda x: x.update(exit_status=0, accepted=True, flags=[]), redigest=True)
    rc, o = tool("record", "check", str(f), "--expect-digest", good)
    check("...and is caught ONLY by the independently retained digest (rc 10)", rc == 10 and "INTEGRITY-MISMATCH" in o, o)
    rc, o = tool("record", "check", str(f), "--require-assurance", "3")
    check("...and --require-assurance 3 refuses to call it verified (rc 6)", rc == 6, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    rewrite(f, lambda x: x.update(command=["true"]), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("modified COMMAND with the digest recomputed: passes level 2 (nothing in the evidence contradicts it)", rc == 0 and "level 2 of 5" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", good)
    check("...only level 3 catches a rewritten command", rc == 10, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    rewrite(f, lambda x: x.update(commit="0" * 40), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("modified REVISION: STALE at every level (it is compared with the real tree), rc 3", rc == 3 and "no longer the one" in o, o)
    # a forger who also claims the CURRENT revision and tree: the claim now matches reality, so only level 3 can object
    rewrite(f, lambda x: x.update(commit=rec["commit"]), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("...restoring the true revision makes it pass again at level 2 (honest limit)", rc == 0, o)
    other = Path(td) / "other"
    other.mkdir()
    sh(other, "init", "-q", "-b", "main", ".")
    (other / "z").write_text("z\n")
    sh(other, "add", "-A")
    sh(other, "commit", "-q", "-m", "z")
    rewrite(f, lambda x: x.update(worktree=str(other)), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("modified WORKTREE IDENTITY to another checkout: STALE (that tree is not the one recorded), rc 3", rc == 3, o)
    rewrite(f, lambda x: x.update(worktree="relative/path"), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("a relative worktree is rc 2, never VALID", rc == 2 and "VALID" not in o, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_VACUOUS, "test")
    check("setup: a vacuous run is NOT accepted and carries the vacuous flag", rec["accepted"] is False and any(x.startswith("vacuous") for x in rec["flags"]))
    rewrite(f, lambda x: x.update(flags=[], accepted=True), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("clearing a flag the LOG implies is caught at level 2 even with the digest recomputed (it is recomputable from the log), rc 5",
          rc == 5 and "flag(s) the evidence implies" in o, o)
    rewrite(f, lambda x: x.update(flags=["vacuous: a test command ran no tests"], accepted=False), redigest=True)
    rewrite(f, lambda x: x["tests"].update(passed=30), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("inflating the recorded test counts is caught at level 2 (the log says otherwise), rc 5", rc == 5 and "test counts" in o, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    d = Path(td) / "ev"
    rc, o = tool("seal", "create", str(d), "--manifest", "SEAL.sha256")
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d))
    check("sealed by the evidence directory's manifest: level 3, rc 0 (and the log is reported covered)",
          rc == 0 and "level 3 of 5" in o and "VERIFIED by seal" in o and "covered" in o, o)
    import shutil as _sh
    outside = Path(td) / "outside-copy.json"
    _sh.copyfile(f, outside)
    rc, o = tool("record", "check", str(outside), "--sealed-by", str(d))
    check("a record that is NOT inside the sealed directory is never 'verified by' that seal, rc 10", rc == 10 and "not inside the sealed directory" in o, o)
    rewrite(f, lambda x: x.update(task="renamed"), redigest=True)
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d))
    check("editing the record after sealing: INTEGRITY-NOT-VERIFIED (the seal names the change), rc 10", rc == 10 and "INTEGRITY-NOT-VERIFIED" in o and "changed" in o, o)
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d), "--manifest", str(d / "SEAL.sha256"))
    check("--manifest given as a path is refused with a message that says so, rc 10", rc == 10 and "plain file name" in o, o)
    rc, o = tool("record", "check", str(f), "--sealed-by", str(Path(td)))
    check("a seal that does not exist is rc 10, never a pass", rc == 10, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")

    def legacy(x):
        x["schema"] = "icn-verification-record/1"
        x.pop("self_digest", None)
        x.pop("expect_markers", None); x.pop("runs_no_tests", None)
    rewrite(f, legacy)
    rc, o = tool("record", "check", str(f))
    check("a HISTORICAL /1 record (no self_digest, no markers) still checks: level 2, labelled legacy", rc == 0 and "level 2 of 5" in o and "legacy" in o, o)
    check("...and says its integrity is not verified", "integrity: NOT verified" in o, o)
    check("a historical record has no newer fields to forge: the same label applies to a hand-edited one (level 3 is the only defence)",
          "self_digest" not in f.read_text())
    rewrite(f, lambda x: x.update(exit_status="0"))
    rc, o = tool("record", "check", str(f))
    check("a wrongly typed field (exit_status \"0\") is rc 2 (not a well-formed record), never VALID", rc == 2 and "VALID" not in o, o)

print("--- record tampering: relabelling, wording, hostile fields, empty evidence, malformed seals ---")
with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, "import sys; sys.exit(7)")
    rewrite(f, lambda x: x.update(exit_status=0, accepted=True, schema="icn-verification-record/1"))
    rc, o = tool("record", "check", str(f))
    check("a /2 record RELABELLED /1 while still carrying self_digest is INCONSISTENT (rc 5), not a legacy pass", rc == 5 and "relabelled" in o, o)
    def strip_to_v1(x):
        x["schema"] = "icn-verification-record/1"; x.pop("self_digest", None); x.pop("expect_markers", None); x.pop("runs_no_tests", None); x.update(exit_status=0, accepted=True)
    rewrite(f, strip_to_v1)
    rc, o = tool("record", "check", str(f))
    check("...a forger who also DELETES the new fields gets a legacy record that passes level 2, but it is labelled WEAK and says only level 3 protects it",
          rc == 0 and "NOT detectable at level 2" in o and "relabelled /1 looks the same" in o, o)
    rc, o = tool("record", "check", str(f), "--require-assurance", "2")
    check("...and --require-assurance 2 REFUSES a legacy record without independent evidence (rc 6): the downgrade cannot satisfy a gate", rc == 6 and "legacy" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", hashlib.sha256(f.read_bytes()).hexdigest(), "--require-assurance", "3")
    check("...while a digest the reader holds still lifts it to level 3", rc == 0 and "level 3 of 5" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", hashlib.sha256(f.read_bytes()).hexdigest())
    check("level 3 says the digest or seal matches what you SUPPLIED and that its independence is not checked (no 'independently retained' claim)",
          "independently retained digest" not in o.replace("--expect-digest", "") and "not checked" in o, o)
    rc, o = tool("record", "check", str(f), "--expect-digest", "")
    check("an EMPTY --expect-digest is rc 2, never 'not supplied'", rc == 2, o)
    rc, o = tool("record", "check", str(f), "--sealed-by", "")
    check("an EMPTY --sealed-by is rc 2", rc == 2, o)

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    for name, mut in {
        "command holding integers": lambda x: x.update(command=[1, 2]),
        "tree_before without head": lambda x: x["tree_before"].pop("head", None),
        "flags holding an integer": lambda x: x.update(flags=[1]),
        "runs_no_tests of the wrong type": lambda x: x.update(runs_no_tests="yes"),
        "expect_markers of the wrong type": lambda x: x.update(expect_markers="abc"),
        "an invalid marker regex": lambda x: x.update(expect_markers=["("]),
    }.items():
        rewrite(f, lambda x, m=mut: m(x), redigest=True)
        rc, o = tool("record", "check", str(f))
        check(f"hostile record field ({name}) is rc 2 with a message, never a traceback", rc == 2 and "Traceback" not in o, o)
        rewrite(f, lambda x: None)
        f.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")
    rewrite(f, lambda x: x.update(expect_markers=["(a+)+$"]), redigest=True)
    lg = Path(rec["log"]["path"]); orig_log = lg.read_text(); lg.write_text("a" * 40 + "b\n")
    rewrite(f, lambda x: x["log"].update(sha256=hashlib.sha256(lg.read_bytes()).hexdigest()), redigest=True)
    rc, o = tool("record", "check", str(f), env={**os.environ, "ICN_EVIDENCE_RECOMPUTE_TIMEOUT": "2"})
    check("a catastrophic-backtracking marker regex is cut off by the recompute timeout: rc 2, not a hang", rc == 2 and "exceeded" in o, o)
    lg.write_text(orig_log)
    f.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")
    rewrite(f, lambda x: x.update(describes_this_tree_only_while="0" * 64), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("describes_this_tree_only_while that disagrees with tree_before is INCONSISTENT (rc 5)", rc == 5 and "describes_this_tree_only_while" in o, o)
    f.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")
    rewrite(f, lambda x: x.update(commit="0" * 40), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("commit that disagrees with tree_before.head is rejected on its own (STALE or INCONSISTENT, never VALID)", rc in (3, 5) and "VALID" not in o.split("\n")[0], o)
    f.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")
    rewrite(f, lambda x: x["tree_before"].update(head="0" * 40), redigest=True)
    rc, o = tool("record", "check", str(f))
    check("tree_before.head edited away from the (still-current) commit is INCONSISTENT on the consistency rule itself (rc 5, named)",
          rc == 5 and "commit differs from tree_before.head" in o, o)
    f.write_text(json.dumps(rec, indent=2, sort_keys=True) + "\n")

with tempfile.TemporaryDirectory() as td:
    r, out, f, rec, good, o = fresh(td, FAKE_GOOD, "test")
    d = Path(td) / "ev"
    tool("seal", "create", str(d), "--manifest", "SEAL.sha256")
    (d / "SEAL.sha256").write_bytes(b"\xff\xfe\x00bad")
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d))
    check("a non-UTF8 seal manifest is rc 10 (NOT SEALED), never a traceback", rc == 10 and "Traceback" not in o, o)
    (d / "SEAL.sha256").write_text("# files=" + "9" * 5000 + "\n")
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d))
    check("a manifest with a 5000-digit count is rc 10, never a traceback", rc == 10 and "Traceback" not in o, o)
    tool("seal", "create", str(d), "--manifest", "SEAL.sha256")
    (d / "link.json").symlink_to(f)
    rc, o = tool("seal", "verify", str(d), "--manifest", "SEAL.sha256")
    check("a symlink added to a sealed directory is refused by seal verify (the symlink rule is pinned)", rc == 10 and "symlink" in o, o)
    (d / "link.json").unlink()
    tool("seal", "create", str(d), "--manifest", "SEAL.sha256")
    rc, o = tool("record", "check", str(f), "--sealed-by", str(d))
    check("the 'log is covered' claim is true when the log is inside the sealed directory", rc == 0 and "log is covered" in o, o)
    other = Path(td) / "other"; other.mkdir(); shutil.copyfile(f, other / f.name)
    tool("seal", "create", str(other), "--manifest", "SEAL.sha256")
    rc, o = tool("record", "check", str(other / f.name), "--sealed-by", str(other))
    check("...and says the log is NOT in the seal when it is outside it", rc == 0 and "NOT in this seal" in o, o)

with tempfile.TemporaryDirectory() as td:
    d = Path(td) / "ev"
    d.mkdir()
    (d / "a").write_text("a\n")
    tool("seal", "create", str(d), "--manifest", "S.sha")
    rc, o = tool("seal", "verify", str(d), "--manifest", str(d / "S.sha"))
    check("`seal verify --manifest <path>` is refused with an explicit message, not 'extra (not sealed)'",
          rc == 10 and "plain file name" in o and "extra" not in o, o)
    rc, o = tool("seal", "verify", str(d), "--manifest", "S.sha")
    check("the plain file name still verifies", rc == 0 and "SEAL OK" in o, o)

print("--- seal: every name it accepts can be verified again ---")
with tempfile.TemporaryDirectory() as td:
    wrong = []
    for k, name in enumerate(["end\n", "mid\ndle", "end\r", "mid\rdle", "end\u2028", "end\x0b", "end\x85", "\n", "end\n\n", " space ", "two  spaces", "tab\t", "# files=9", "\u00e9", "a  b\u200b"]):
        d = Path(td) / str(k); d.mkdir(); (d / name).write_text("x\n"); (d / "plain.log").write_text("y\n")
        rc, o = tool("seal", "create", str(d)); rc2, o2 = tool("seal", "verify", str(d))
        if (rc == 0) != (rc2 == 0) or (rc == 0) != (k > 8) or "Traceback" in o + o2:
            wrong.append((name, rc, rc2, o))
    check("seal: a name with a line break anywhere is refused, and every accepted name verifies", not wrong, wrong)

print("--- a directory that cannot be listed is never passed over in silence ---")
if os.geteuid() == 0:
    print("  skip  root can list every directory")
else:
    for where in (".claude/agents/private", ".claude/agents", "docs/private"):
        for mode in (0o000, 0o100, 0o400):
            with tempfile.TemporaryDirectory() as td:
                r = repo(td)
                hidden = r / where
                hidden.mkdir(parents=True)
                (hidden / "AGENTS.md").write_text("one\n")
                cfg, fr, sealed = Path(td) / "cfg.json", Path(td) / "fr.json", Path(td) / "sealed"
                tool("config", "snapshot", "--repo", str(r), "--out", str(cfg), "--provider", "claude")
                snapshot(r, fr)
                shutil.copytree(r / where.split("/")[0], sealed)
                tool("seal", "create", str(sealed), "--manifest", "S.sha")
                inner = sealed / "/".join(where.split("/")[1:])
                closed = [hidden, inner]
                what = f"{where} mode {mode:03o}"
                try:
                    for p in closed:
                        p.chmod(mode)
                    rc, o = tool("config", "check", str(cfg), "--declared-scope-covered-only")
                    check(f"config check, {what}: unknown, not current (rc 6)", rc == 6 and "unreadable" in o, (rc, o))
                    tool("config", "snapshot", "--repo", str(r), "--out", str(cfg), "--provider", "claude")
                    rc, o = tool("config", "check", str(cfg), "--declared-scope-covered-only")
                    check(f"config check of a snapshot taken then, {what}: also unknown", rc == 6 and "unreadable" in o, (rc, o))
                    (r / "AGENTS.md").write_text("new\n")
                    rc, o = tool("config", "check", str(cfg), "--declared-scope-covered-only")
                    (r / "AGENTS.md").unlink()
                    check(f"config check, {what}, and another file really changed: never current", rc in (3, 6), (rc, o))
                    rc, o = tool("frame", "check", str(fr))
                    check(f"frame check, {what}: not valid", rc != 0, (rc, o))
                    rc, o = tool("frame", "snapshot", "--repo", str(r))
                    check(f"frame snapshot, {what}: refused, and says why", rc != 0 and "unreadable" in o and "Traceback" not in o, (rc, o))
                    rc, o = tool("scope", "--repo", str(r), "--allow", "**")
                    check(f"scope, {what}: not a clean result", mode == 0o400 or rc not in (0, 7), (rc, o))
                    rc, o = tool("seal", "verify", str(sealed), "--manifest", "S.sha")
                    check(f"seal verify, {what}: not OK, and says why", rc == 10 and "cannot be read" in o and "Traceback" not in o, (rc, o))
                    rc, o = tool("seal", "create", str(sealed), "--manifest", "T.sha")
                    check(f"seal create, {what}: refused, no manifest written", rc == 10 and "cannot be read" in o and not (sealed / "T.sha").exists(), (rc, o))
                finally:
                    for p in closed:
                        p.chmod(0o755)

if os.geteuid() != 0:
    with tempfile.TemporaryDirectory() as td:
        r = repo(td)
        (r / "AGENTS.md").write_text("one\n")
        (r / "locked.txt").write_text("one\n")
        (r / "ignored").mkdir()
        (r / ".gitignore").write_text("ignored/\n")
        cfg = Path(td) / "cfg.json"
        tool("config", "snapshot", "--repo", str(r), "--out", str(cfg), "--provider", "claude")
        (r / "AGENTS.md").write_text("two\n")
        rc, o = tool("config", "check", str(cfg), "--declared-scope-covered-only")
        check("a readable change is still VERIFIED-CHANGED (rc 3)", rc == 3 and "AGENTS.md" in o, (rc, o))
        (r / "ignored").chmod(0)
        rc, o = tool("frame", "snapshot", "--repo", str(r))
        check("an ignored directory that cannot be listed does not stop a frame: ignored files are not covered", rc == 0, (rc, o))
        (r / "ignored").chmod(0o755)
        (r / "locked.txt").chmod(0)
        rc, o = tool("frame", "snapshot", "--repo", str(r))
        check("an untracked file that cannot be read: no frame, and it says which", rc != 0 and "locked.txt" in o and "Traceback" not in o, (rc, o))

print("--- record: runs that overlap never share a log or a record ---")
with tempfile.TemporaryDirectory() as td:
    r, ev, go = repo(td), Path(td) / "ev", Path(td) / "go"

    def start(*cmd: str) -> subprocess.Popen:
        return subprocess.Popen([sys.executable, "-I", str(TOOL), "record", "run", "--task", "t", "--out", str(ev), "--cwd", str(r), "--", *cmd],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    slow = start("sh", "-c", f"echo slow-output; until [ -e '{go}' ]; do sleep 0.05; done")
    limit = time.time() + 30
    while time.time() < limit and not any(p.stat().st_size for p in ev.glob("t.*.log")):
        time.sleep(0.05)
    fast = start("echo", "fast-output").wait(timeout=60)
    go.touch()
    rcs = [slow.wait(timeout=60), fast]
    many = [start("echo", f"many-{i}-output") for i in range(8)]
    rcs += [p.wait(timeout=60) for p in many]
    recs = [json.loads(p.read_text()) for p in sorted(ev.glob("t.*.json"))]
    check("each of ten overlapping runs leaves its own record", rcs == [0] * 10 and len(recs) == 10, (rcs, len(recs)))
    check("...with its own log, holding only its own command's output", len({x["log"]["path"] for x in recs}) == 10 and all(
        Path(x["log"]["path"]).read_text().split() == [w for w in " ".join(x["command"]).replace(";", " ").split() if w.endswith("-output")]
        for x in recs), [(x["command"], Path(x["log"]["path"]).read_text()) for x in recs])
    check("...and every one of them checks as valid", all(tool("record", "check", str(p))[0] == 0 for p in ev.glob("t.*.json")))
    (ev / "u.1.log").write_text("left by an interrupted run\n")
    tool("record", "run", "--task", "u", "--out", str(ev), "--cwd", str(r), "--", "true")
    check("a log left by an interrupted run is kept, and the next run takes the next number",
          (ev / "u.1.log").read_text().startswith("left") and (ev / "u.2.json").exists() and not (ev / "u.1.json").exists())

print("--- nothing that went unseen may read as fine ---")
T = tempfile.TemporaryDirectory


def rec(r, ev, *cmd):
    rc, o = tool("record", "run", "--task", "t", "--out", str(ev), "--cwd", str(r), "--", *cmd)
    return rc, o.splitlines()[0]


def j(p, obj):
    p.write_text(json.dumps(obj))
    return str(p)


with T() as td:
    r, ev = repo(td), Path(td) / "ev"
    for c in (["bash", "-lc", "false | cat"], ["env", "bash", "-c", "false | cat"], ["bash", "-e", "-u", "-c", "false | cat"], ["timeout", "9", "sh", "-c", "false | cat"]):
        rc, o = rec(r, ev, *c); check(f"masked pipeline refused: {c}", rc == 5, o)
    rc, o = rec(r, ev, "bash", "-o", "pipefail", "-c", "true | cat"); check("pipefail given as an option is accepted", rc == 0, o)
    (r / "test_s.py").write_text("import unittest\nclass A(unittest.TestCase):\n    @unittest.skip('x')\n    def test_a(self): pass\n")
    (r / "test_p.py").write_text("import unittest\nclass A(unittest.TestCase):\n    def test_a(self): pass\n")
    rc, o = rec(r, ev, sys.executable, "-B", "-m", "unittest", "test_s"); check("unittest, all skipped, refused", rc == 5, o)
    rc, o = rec(r, ev, sys.executable, "-B", "-m", "unittest", "test_p"); check("unittest, one passed, accepted", rc == 0 and "passed=1" in o, o)
    fake = r / "cargo"; fake.write_text("#!/bin/sh\necho Finished\n"); fake.chmod(0o755)
    rc, o = rec(r, ev, str(fake), "t", "--no-run"); check("`cargo t --no-run` refused", rc == 5, o)
    rc, o = rec(r, ev, "printf", "running 1 test\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\nrunning 40 tests\n")
    check("a suite that never reported its result is refused", rc == 5, o)
    for c in ("false | cat # pipefail", "# set -o pipefail\nfalse | cat", "echo '; set -o pipefail;'; false | cat", "false | cat; set -o pipefail", "set -o pipefail; set +o pipefail; false | cat",
              "if false; then set -o pipefail; fi; false | cat", "set -e; false | cat", "set -- -o pipefail; false | cat"):
        rc, o = rec(r, ev, "bash", "-c", c); check(f"pipefail that is not in force does not excuse a pipeline: {c!r}", rc == 5, o)
    for a in ("-o pipefail +o pipefail -c", "-c -o pipefail +o pipefail", "-eo pipefail +eo pipefail -c", "-c -", "+o pipefail -c --", "-o errexit -c"):
        rc, o = rec(r, ev, "bash", *a.split(), "false | cat"); check(f"options that leave pipefail off do not excuse a pipeline: bash {a}", rc == 5, o)
    P = "false | true"
    for cmd in (["bash", "-noprofile", "-norc", "-c", P], ["bash", "-login", "-c", P], ["bash", "-rcfile", "/dev/null", "-c", P], ["zsh", "-oerrexit", "-c", P],
                ["zsh", "-o", "pipefail", "+opipefail", "-c", P], ["zsh", "-o", "pipefail", "--no-pipefail", "-c", P], ["zsh", "--emulate", "csh", "-c", P],
                ["rbash", "-c", P], ["zsh5", "-c", P], ["/opt/bash5.2", "-c", P], ["busybox", "ash", "-c", P], ["env", "-S", f'bash -c "{P}"'], ["env", "-S", "bash -c", P],
                ["env", "--split-string=bash -c", P], ["flock", "/dev/null", "-c", P], ["script", "-qec", P, "/dev/null"], ["bash", "-c", f"set -o bogus -o pipefail; {P}"],
                ["bash", "-c", f"set -k -Z -o pipefail; {P}"], ["zsh", "-o", "pipefail", "-c", f"emulate -R zsh; {P}"], ["bash", "-c", f"set -o pipefail; x=fail; set +o pipe$x; {P}"],
                ["bash", "-oo", "pipefail", "errexit", "-c", P],      # harmless, but only common spellings are cleared
                ["bash", "-c", 'eval "$1"', "_", P], ["bash", "-o", "pipefail", "-c", 'eval "$1"', "_", P], ["bash", "-o", "pipefail", "-c", f"x=1\neval $x; {P}"],
                ["ssh", "host", "bash", "-o", "pipefail", "-c", P], ["watch", "bash", "-o", "pipefail", "-c", P], ["sg", "users", "-c", P], ["npx", "-c", P], ["npm", "exec", "-c", P],
                ["env", f'-Sbash -c "{P}"'], ["env", "-Sbash", "-c", P], ["env", "--split-string=bash", "-c", P], ["docker", "exec", "c", f"bash -c '{P}'"],
                ["bash", "-o", "pipefail", "-c", f"bash -c '{P}'"], ["bash", "-o", "pipefail", "-c", '"$@"', "_", "bash", "-c", P], ["docker", "exec", "bash", "sh", "-c", P],
                ["bash", "-c", "-o", "pipefail", "-oo", "pipefail", "errexit", f"set +o pipefail; {P}"], ["bash", "-c", f"set -o pipefail; shopt -u -o pipe$x; {P}"],
                ["env", "SHELL=/bin/bash", "script", "-qec", P, "/dev/null"], ["env", "SHELL=/bin/bash", "flock", "/dev/null", "-c", P], ["env", "FILTER=a|b", "flock", "/dev/null", "-c", P],
                ["env", "FILTER=a|b", "bash", "-c", P], ["docker", "run", "--rm", "--entrypoint", "bash", "alpine", "-c", P], ["docker", "run", "--entrypoint=bash", "img", "-c", P],
                ["docker", "run", "bash:5", "-c", P], ["su", "-s", "/bin/bash", "www-data", "-c", P], ["su", "--shell=/bin/bash", "u", "-c", P], ["sudo", "-u", "zsh", "bash", "-c", P],
                ["bash", "-o", "pipefail", "-c", f"ssh host '{P}'"], ["bash", "-o", "pipefail", "-c", f"flock /dev/null -c '{P}'"], ["bash", "-o", "pipefail", "-c", f"sh -ce '{P}'"],
                ["env", f"CMD={P}", "bash", "-c", 'eval "$CMD"'], ["bash", "-o", "pipefail", "-c", f"ssh host 'set -e\n{P}'"], ["bash", "-o", "pipefail", "-c", f"ssh host \\\n '{P}'"],
                ["bash", "-o", "pipefail", "-c", f"ssh 'host' \"echo 'x'; {P}\""], ["env", "-u", "X", "-S", "bash -c", P], ["flock", "/dev/null", f"-c{P}"],
                *(["bash", "-euo", "pipefail", "-c", x] for x in (f"cat <({P})", f"cat <(cd /; {P})", f'echo "n=$({P})"', f"export x=$({P})", f"cat <<< \"$({P})\"", f"echo `{P}`", f"x=$(echo $({P}))", f"tee >({P})", f"echo \"done; n=$({P})\"", f"x=$({P}) true", f"x=1 && export y=$({P})", f"x=$(y=$({P}); echo $y)", f"x=$({P}; echo 1)")),
                ["bash", "-o", "pipefail", "-c", f'ssh host "echo \\"x\\"; {P}"'], ["env", "-uCC", "-Sbash", "-c", P], ["env", "-a", "x", "-Sbash", "-c", P], ["env", "--uns", "X", "-Sbash", "-c", P],
                *(["env", f"CMD={P}", *c] for c in (["flock", "f", "-c", 'eval "$CMD"'], ["bash", "-c", 'e\\val "$CMD"'], ["bash", "-c", 'source /dev/stdin <<< "$CMD"'], ["bash", "-c", 'ssh h "$CMD"'],
                                                       ["bash", "-o", "pipefail", "-c", 'flock f -c "$CMD"; a | b'])), ["bash", "-o", "pipefail", "-c", f"bash \\\n -c '{P}'"],
                ["bash", "-o", "pipefail", "-c", f"bash <<< '{P}'"], ["fish", "-o", "pipefail", "-c", P], ["bash-static", "-c", P], ["bash", "-o", "pipefail", "-c", f"s${{z}}et +o pipe${{z}}fail; {P}"]):
        check(f"a pipeline that may hide a failure: {cmd}", _m.masked_pipeline(cmd))
    for cmd in (["bash", "-o", "pipefail", "-c", P], ["bash", "-euo", "pipefail", "-c", P], ["bash", "-lc", f"set -euo pipefail; {P}"], ["timeout", "9", "bash", "-eo", "pipefail", "-c", P],
                ["zsh", "-c", f"set -o pipefail; {P}"], ["bash", "-c", "make || exit 1"], ["pytest", "-k", "a|b"], ["cargo", "test", "--", "a|b"], ["bash", "run.sh"],
                ["bash", "-Eeuo", "pipefail", "-c", P], ["bash", "-c", f"set -Eeuo pipefail; {P}"], ["bash", "run.sh", "--filter", "a|b"], ["xargs", "grep", "-E", "a|b"],
                ["bash", "-c", f"set -euo pipefail; shopt -s globstar; set -- a b; {P}"], ["bash", "-O", "globstar", "-o", "pipefail", "-c", P], ["bash", "-o", "pipefail", "-ic", P],
                ["bash", "-c", "set -euo pipefail; echo 'data set' | cat"], ["bash", "-o", "pipefail", "-c", 'grep -E "$1" f | cat', "_", "a|b"], ["bash", "-o", "pipefail", "-c", P, "bash"],
                ["env", "FILTER=a|b", "bash", "-o", "pipefail", "-c", P], ["flock", "/dev/null", "bash", "-o", "pipefail", "-c", P], ["bash", "-o", "pipefail", "-c", "ssh host uptime | tee log"],
                ["bash", "-o", "pipefail", "-c", 'ssh host "cargo test" | tee log'], ["bash", "-o", "pipefail", "-c", "flock l cargo test 'x' | tee log"], ["bash", "-o", "pipefail", "-c", "ssh h 'a || b' | tee log"],
                ["env", "R=x", "cargo", "nextest", "run", "--status-level", "fail", "-E", "test(a) | test(b)"], ["env", "A=b", "cargo", "test", "--", "--skip", "a|b"], ["env", "A=b", "rg", "-S", "a|b"],
                ["env", "-u", "X", "-C", "d", "rg", "-S", "a|b"], ["env", "-i", "--unset=X", "A=a|b", "cargo", "test"],
                *(["bash", "-euo", "pipefail", "-c", x] for x in ("diff <(sort a) <(sort b) | cat", "echo $((1|2)) | cat", 'echo "$(pwd)" | cat')), ["bash", "-o", "pipefail", "-c", 'ssh host "echo \\"x\\"" | tee log'],
                ["env", "FILTER=a|b", "bash", "-c", "cargo test"], ["bash", "-o", "pipefail", "-c", "echo 1+foo | cat"], ["docker", "exec", "c", "bash", "-o", "pipefail", "-c", P], ["bash", "scripts/w.sh", "bash", "-o", "pipefail", "-c", P],
                ["grep", "-rE", "a|b", "d/script"], ["env", "SHELL=/bin/bash", "grep", "-E", "a|b", "f"], ["bash", "-lc", "set -euo pipefail; bash scripts/x.sh | tee log"]):
        check(f"not a pipeline that may hide a failure: {cmd}", not _m.masked_pipeline(cmd))
    t0 = time.time(); _m.masked_pipeline(["bash", "-o", "pipefail", "-c", "sh " * 40000 + "| x"]); [_m.masked_pipeline(["bash", "-o", "pipefail", "-c", x * 20000 + "| x"]) for x in ("ssh ' ", "ssh \" ", "ssh 'a' ")]
    check("a very long script is judged in reasonable time", time.time() - t0 < 20, time.time() - t0)
    dim = "\x1b[32m\x1b[1m"
    for name, plain in (("pytest", "===== 3 passed, 1 skipped in 0.10s ====="), ("libtest", "running 3 tests\ntest result: ok. 3 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s")):
        coloured = "\n".join("".join(dim + w + "\x1b[0m" for w in re.split(r"(?<= )", line)) for line in plain.split("\n"))
        check(f"coloured {name} output is counted like plain output", _m.parse_tests(coloured) == _m.parse_tests(plain) and _m.parse_tests(plain)["passed"] == 3, _m.parse_tests(coloured))
        check(f"coloured {name} output raises no flag, and a marker may name the plain text", _m.derive_flags(["cargo", "test"], coloured, _m.parse_tests(coloured), 0, ["3 passed"], {"tree_sha256": "a", "head": "b"}, {"tree_sha256": "a", "head": "b"}) == [], coloured)
    check("a script whose file name holds `unittest` is not taken for a test run", not _m.looks_like_tests(["bash", "unittest-report.sh"]) and _m.looks_like_tests(["bash", "-lc", "cd x; pytest"]))
    for c in ("shopt -uo pipefail; false | cat", "set +eo pipefail; false | cat", "set +o 'pipefail'; false | cat"):
        rc, o = rec(r, ev, "bash", "-o", "pipefail", "-c", c); check(f"pipefail given as an option and turned off by the script: {c!r}", rc == 5, o)
    for a in ("+o pipefail -o pipefail -c", "-o pipefail -c --", "--norc -c -eo pipefail"):
        rc, o = rec(r, ev, "bash", *a.split(), "true | cat"); check(f"options that leave pipefail on are accepted: bash {a}", rc == 0, o)
    for c in ("set -o pipefail; true | cat", "set -euo pipefail\ntrue | cat", "set -e; set -o pipefail && true | cat", "  set -o pipefail -e\ntrue | cat"):
        rc, o = rec(r, ev, "bash", "-c", c); check(f"pipefail that is in force is accepted: {c!r}", rc == 0, o)
    rc, o = rec(r, ev, "bash", "-c", "echo cargo test"); check("a test command inside a shell script needs a summary too", rc == 5, o)
    rc, o = rec(r, ev, "bash", "-c", "[ -e a.txt ] || exit 3"); rc2, o2 = rec(r, ev, "test", "-e", "a.txt"); check("the program `test` is not a test run, and `||` is not a pipe", rc == 0 and rc2 == 0, o + o2)
    rc, o = tool("record", "run", "--task", "m", "--out", str(ev), "--cwd", str(r), "--expect-marker", "", "--", "true"); check("a marker that matches nothing at all is refused", rc == 5, o)

with T() as td:
    top = Path(os.path.realpath(td)); (top / "r/icn/src").mkdir(parents=True)
    def own(*tasks): return tool("ownership", j(top / "t.json", {"tasks": list(tasks)}))
    a, w = {"id": "a", "worktree": str(top / "r"), "paths": ["x"]}, str(top / "r")
    for n, b in (("no paths", {"id": "b", "worktree": w}), ("no worktree", {"id": "b", "paths": ["x"]}),
                 ("paths a string", {"id": "b", "worktree": w, "paths": "x"}), ("relative worktree", {"id": "b", "worktree": "r", "paths": ["x"]})):
        rc, o = own(a, b); check(f"a task with {n} is not reported as clean", rc != 0, o)
    rc, o = own(a, {"id": "b", "worktree": w, "paths": []}); check("an explicit empty list means it writes nothing", rc == 0, o)
    rc, o = own({**a, "paths": ["f{1..3}.rs"]}, {"id": "b", "worktree": w, "paths": ["f2.rs"]}); check("a brace range meets its members", rc == 8, o)
    rc, o = own({**a, "paths": ["icn/src/a.rs"]}, {"id": "b", "worktree": w + "/icn", "paths": ["src/a.rs"]}); check("nested worktrees meet", rc == 8, o)
    rc, o = own(a, {"id": "b", "worktree": w, "paths": [w + "/x"]}); check("absolute and relative path meet", rc == 8, o)
    rc, o = own({**a, "worktree": "/no/such/r", "paths": ["icn/a"]}, {"id": "b", "worktree": "/no/such/r/icn", "paths": ["a"]}); check("nested absent worktrees meet", rc == 8, o)

def edits(name, prep, edit):
    with T() as td:
        r = repo(td); prep(r); f, v = Path(td) / "f.json", Path(td) / "v.json"; snapshot(r, f)
        tool("review", "bind", "--repo", str(r), "--out", str(v), "--reviewer", "x", "--author", "y"); edit(r)
        rc, o = tool("frame", "check", str(f)); check(f"{name}: frame is STALE", rc == 3, o)
        rc, o = tool("review", "check", str(v)); check(f"{name}: review is STALE", rc == 3, o)
        rc, o = tool("scope", "--repo", str(r), "--allow", "none"); check(f"{name}: scope shows it", rc == 7, o)
w2 = lambda r: (r / "a.txt").write_text("two\n")
edits("diff.external", lambda r: sh(r, "config", "diff.external", "true"), w2)
def tc(r): (r / ".git/info/attributes").write_text("*.txt diff=q\n"); sh(r, "config", "diff.q.textconv", "echo same #")
edits("textconv", tc, w2)
def st(r): w2(r); sh(r, "add", "a.txt"); (r / "a.txt").write_text("one\n")
edits("staged only", lambda r: None, st)
def sub(r):
    s = r.parent / "s"; s.mkdir(); sh(s, "init", "-q", "."); (s / "z").write_text("1"); sh(s, "add", "z"); sh(s, "commit", "-qm", "1")
    sh(r, "-c", "protocol.file.allow=always", "submodule", "--quiet", "add", str(s), "m"); sh(r, "config", "-f", ".gitmodules", "submodule.m.ignore", "all"); sh(r, "add", ".gitmodules"); sh(r, "commit", "-qm", "m")
def mv(r): (r / "m/z").write_text("2"); sh(r / "m", "commit", "-qam", "2")
edits("submodule ignore=all", sub, mv)
def sw(flag):
    def e(r): sh(r, "update-index", flag, "a.txt"); w2(r)
    return e
def md(flag):
    def e(r): sh(r, "update-index", flag, "a.txt"); (r / "a.txt").chmod(0o755)
    return e
def same_time(r):       # git keeps the change time it saw in the index, so the timestamps below are the only thing put back
    sh(r, "config", "core.trustctime", "false"); sh(r, "config", "core.checkStat", "minimal"); os.utime(r / "a.txt", (1_600_000_000,) * 2); sh(r, "status")
def watcher(r):
    h = r.parent / "watcher"; h.write_text("#!/bin/sh\nprintf 'tok\\0'\n"); h.chmod(0o755); sh(r, "config", "core.fsmonitor", str(h)); sh(r, "config", "core.fsmonitorHookVersion", "2"); sh(r, "status"); sh(r, "status")
def quiet(r): time.sleep(1.1); (r / "a.txt").write_text("two\n"); os.utime(r / "a.txt", (1_600_000_000,) * 2); check("the edit is one git itself does not show", sh(r, "status", "--porcelain") == "", sh(r, "status", "--porcelain"))
edits("same size and time, change time not trusted", same_time, quiet)
edits("a file watcher that reports nothing", watcher, quiet)

for flag in ("--skip-worktree", "--assume-unchanged"):
    edits(flag, lambda r: None, sw(flag))
    edits(f"{flag}, executable bit only", lambda r: None, md(flag))
    edits(f"{flag}, deleted", lambda r: None, lambda r, flag=flag: (sh(r, "update-index", flag, "a.txt"), (r / "a.txt").unlink()))
    edits(f"{flag}, replaced by a directory", lambda r: None, lambda r, flag=flag: (sh(r, "update-index", flag, "a.txt"), (r / "a.txt").unlink(), (r / "a.txt").mkdir()))
    edits(f"{flag}, replaced by a link", lambda r: None, lambda r, flag=flag: (sh(r, "update-index", flag, "a.txt"), (r / "a.txt").unlink(), (r / "a.txt").symlink_to("one\n")))
    edits(f"{flag}, submodule deleted", sub, lambda r, flag=flag: (sh(r, "update-index", flag, "m"), shutil.rmtree(r / "m")))
    edits(f"{flag}, submodule replaced by a file", sub, lambda r, flag=flag: (sh(r, "update-index", flag, "m"), shutil.rmtree(r / "m"), (r / "m").write_text("x")))
    edits(f"{flag}, submodule at another commit", sub, lambda r, flag=flag: (sh(r, "update-index", flag, "m"), mv(r)))

with T() as td:
    r = repo(td); v = Path(td) / "v.json"
    rc, o = tool("review", "bind", "--repo", str(r), "--out", str(v), "--reviewer", "", "--author", "y"); rc2, o2 = tool("review", "check", str(v)) if v.exists() else (2, "")
    check("an empty reviewer is not independent", rc != 0 or rc2 != 0, o2)
    tool("review", "bind", "--repo", str(r), "--out", str(v), "--reviewer", "x", "--author", "x"); d = json.loads(v.read_text()); d["counts_as_independent"] = True; j(v, d)
    rc, o = tool("review", "check", str(v)); check("independence is recomputed", rc != 0, o)
    tool("review", "bind", "--repo", str(r), "--out", str(v), "--reviewer", "x", "--author", "y", "--scope", "docs only", "--findings", "BLOCKER: boom")
    rc, o = tool("review", "check", str(v)); check("scope and findings are shown", "docs only" in o and "boom" in o, o)

with T() as td:
    r = repo(td); v = Path(td) / "i.json"; A = ["--session", "s", "--scope", "s", "--owner", "o", "--evidence", "e", "--state", "st"]
    tool("identity", "snapshot", "--repo", str(r), "--out", str(v), *A); (r / "b").write_text("b"); sh(r, "add", "b"); sh(r, "commit", "-qm", "b")
    rc, o = tool("identity", "check", str(v)); check("a moved commit is not plain VALID", rc != 0 or "not checked" in o, o)
    d = json.loads(v.read_text()); d["worktree"] = "relative"; j(v, d); rc, o = tool("identity", "check", str(v)); check("a relative worktree is INVALID", rc != 0, o)

with T() as td:
    r = repo(td); v = Path(td) / "c.json"; (r / "CLAUDE.md").write_text("see @README and @docs/Makefile\n"); (r / "README").write_text("1"); (r / "docs").mkdir(); (r / "docs/Makefile").write_text("1")
    (r.parent / ".claude").mkdir(); (r.parent / ".claude/CLAUDE.md").write_text("1"); snap = lambda *x: tool("config", "snapshot", "--repo", str(r), "--out", str(v), "--provider", "p", *x)
    for n, f in (("@README", r / "README"), ("@docs/Makefile", r / "docs/Makefile"), ("an ancestor's .claude/CLAUDE.md", r.parent / ".claude/CLAUDE.md")):
        snap(); f.write_text(f.read_text() + "2"); rc, o = tool("config", "check", str(v), "--declared-scope-covered-only"); check(f"a change to {n} is seen", rc == 3, o)
    snap("--user-file", str(Path(td) / "typo.md")); check("an absent user file is not 'covered'", json.loads(v.read_text())["surfaces"]["user-files"] != "covered", v.read_text()[-600:])

with T() as td:
    for n, x, extra in (("milliseconds", 1e12, {}), ("the future", 2000, {}), ("a NaN limit", 1, {"stale_after_s": float("nan")}), ("an infinite limit", 1, {"stale_after_s": float("inf")})):
        rc, o = tool("session-state", j(Path(td) / "s.json", {"now": 1000, "this_host": "h", **extra, "sessions": [{"id": "a", "host": "h", "registration": "ok", "last_seen": x}]}))
        check(f"{n} is not shown as live", rc != 0 or '"state": "registered-local"' not in o, o)

with T() as td:
    r = repo(td); (r / "ab/src").mkdir(parents=True); (r / "ab/src/a.rs").write_text("l\n" * 20); sh(r, "add", "-A"); sh(r, "commit", "-qm", "x"); (r / "src").mkdir()
    (r / "ab/src/a.rs").rename(r / "src/b.rs"); sh(r, "add", "-N", "src/b.rs")
    rc, o = tool("scope", "--repo", str(r), "--allow", "src/**"); check("the old path of an unstaged rename is out of scope", rc == 7 and "ab/src/a.rs" in o, o)
    f = Path(td) / "f.json"; snapshot(r, f); d = json.loads(f.read_text()); d["created_at"] = "2099-01-01T00:00:00Z"; j(f, d); rc, o = tool("frame", "check", str(f)); check("a frame from the future is not VALID", rc != 0, o)
    o2 = Path(td) / "other"; o2.mkdir(); sh(o2, "init", "-q", "-b", "elsewhere", "."); (o2 / "q").write_text("q"); sh(o2, "add", "q"); sh(o2, "commit", "-qm", "q")
    tool("frame", "snapshot", "--repo", str(r), "--out", str(f), env={**os.environ, "GIT_DIR": str(o2 / ".git"), "GIT_WORK_TREE": str(o2)}); check("--repo wins over an inherited GIT_DIR", json.loads(f.read_text())["branch"] == "main", f.read_text()[:300])
    s = Path(td) / "seal"; s.mkdir(); (s / "e.txt").write_text("evidence"); rc, o = tool("seal", "create", str(s), "--manifest", "e.txt"); check("a seal never overwrites evidence", (s / "e.txt").read_text() == "evidence", o)
    os.mkfifo(s / "p"); rc, o = tool("seal", "create", str(s)); check("a FIFO is not silently left out of a seal", rc != 0, o)

with T() as td:
    r = repo(td); f = Path(td) / "f.json"; sub(r); snapshot(r, f); sh(r, "update-index", "--skip-worktree", "m"); shutil.rmtree(r / "m"); (r / "m").mkdir()
    rc, o = tool("frame", "check", str(f)); check("a hidden submodule that is merely not checked out is not an edit", rc == 0, o)
with T() as td:
    r = repo(td); f = Path(td) / "f.json"; (r / "b.txt").write_text("b\n"); sh(r, "add", "b.txt"); sh(r, "commit", "-qm", "b")
    w2(r); snapshot(r, f); sh(r, "add", "a.txt"); rc, o = tool("frame", "check", str(f)); check("staging an edit as it stands is not a change of the tree", rc == 0, o)
    snapshot(r, f); sh(r, "sparse-checkout", "set", "--no-cone", "/a.txt"); rc, o = tool("frame", "check", str(f)); check("a file left out by a sparse checkout is not an edit", not (r / "b.txt").exists() and rc == 0, o)
    sh(r, "sparse-checkout", "set", "--no-cone", "/a.txt", "/b.txt"); sh(r, "update-index", "--skip-worktree", "b.txt"); (r / "b.txt").unlink()
    rc, o = tool("scope", "--repo", str(r), "--allow", "a.txt"); check("...but a deleted file that the sparse rules include is one, and the advice brings it back", rc == 7 and "git show :b.txt" in o and sh(r, "show", ":b.txt") == "b\n", o)
    (r / "b.txt").write_text("hidden\n"); sh(r, "sparse-checkout", "disable"); sh(r, "update-index", "--skip-worktree", "b.txt")       # with sparse rules on, git drops the flag of a file that exists
    rc, o = tool("scope", "--repo", str(r), "--allow", "a.txt"); check("the advice for a hidden edit does not offer an empty diff", rc == 7 and "copy" in o and " diff " not in o.replace("no diff ", ""), o)
    print("--- a wrong shape is an error, never an empty answer")
    H = "a" * 40; ok_ci = {"required": ["T"], "pr_head_sha": H, "claim_requires": ["T"], "checks": [{"name": "T", "bucket": "pass", "head_sha": H}]}
    two = [{"id": str(n), "worktree": str(r), "paths": [f"p{n}/**"], "agent": f"g{n}", "cargo_target": f"/t/{n}"} for n in (1, 2)]
    ses = {"now": 1000, "this_host": "h", "sessions": [{"id": "a", "host": "h", "registration": "ok", "last_seen": 990}]}
    sh(r, "checkout", "-q", "."); snapshot(r, f); fr = json.loads(f.read_text()); rv = Path(td) / "rv.json"; tool("review", "bind", "--repo", str(r), "--reviewer", "b", "--author", "a", "--out", str(rv)); rv = json.loads(rv.read_text())
    for cmd, good, at, wrong in (
            ("ci-classify", ok_ci, "required", ({}, "", "T", [""], [1], [{}], True)), ("ci-classify", ok_ci, "claim_requires", ({}, "", [1])), ("ci-classify", ok_ci, "checks", ({}, "", "x", [1], [{}], [{"name": ""}])),
            ("ci-classify", ok_ci, "pr_head_sha", (1, ["x"], {})), ("ownership", {"tasks": two}, "tasks", ([], {}, "", None, [1], [two[0], {**two[1], "agent": 1}], [two[0], {**two[1], "cargo_target": ["x"]}])),
            ("session-state", ses, "sessions", ({}, "", None, [1], [{}], [{"id": ["a"]}], [{"id": "a", "host": ["h"]}])), ("session-state", ses, "this_host", (1, ["h"])),
            ("lifecycle", {"change_exists": True, "claims": ["implemented"]}, "claims", ({}, "", "implemented", [1])),
            ("frame check", fr, "active_builds", ("", {}, [1], [{}])), ("frame check", fr, "tree", ("x", [], {}, None)), ("frame check", fr, "created_at", (1, None, "", "yesterday")), ("frame check", fr, "head", (1, None)),
            ("review check", rv, "reviewer", (1, ["b"], True)), ("review check", rv, "findings", (None, "", "x", {}, [1])), ("review check", rv, "head", (None, 1))):
        go = lambda doc: tool(*cmd.split(), j(Path(td) / "shape.json", doc))
        rc, o = go(good); bad = [(w, x) for w in wrong for x in [go({**good, at: w})[0]] if x != 2]
        check(f"{cmd}: every wrong `{at}` is refused with an error", rc in (0, 11) and not bad, (rc, bad, o[:300]))
        check(f"{cmd}: a whole input that is no object is refused", all(go(w)[0] != 0 for w in (None, 1, "x", [1])))
    idn = Path(td) / "idn.json"; tool("identity", "snapshot", "--repo", str(r), "--out", str(idn), *sum((["--" + k, "x"] for k in ("session", "scope", "owner", "evidence", "state")), [])); idn = json.loads(idn.read_text())
    rcs = [tool("identity", "check", j(Path(td) / "n.json", d))[0] for d in [idn] + [{**idn, k: ["x"]} for k in ("owner", "scope", "state", "session", "branch")]]; check("identity check: a field that is no text is refused", rcs[0] == 0 and 0 not in rcs[1:], rcs)
    rc, o = tool("ci-classify", j(Path(td) / "n.json", {**ok_ci, "required": None})); check("a required set that is null stays an answer: unknown", rc == 14, o)
    rc, o = tool("review", "check", j(Path(td) / "n.json", {**rv, "counts_as_independent": "x"})); check("independence is true or it is not claimed", rc != 0 and "NOT independent" in o, o)
    for d, g, want in (("/", "src/**/*.rs", True), (".", "src/**/*.rs", True), ("//", "**", True), ("/", "x.txt", True), ("src", "src/**/*.rs", True), ("docs", "src/**/*.rs", False)):
        t2 = [{**two[0], "paths": [d]}, {**two[1], "paths": [g]}]
        rc, o = tool("ownership", j(Path(td) / "o.json", {"tasks": t2})); rc2, _ = tool("ownership", j(Path(td) / "o.json", {"tasks": [{**t2[0], "paths": [g]}, {**t2[1], "paths": [d]}]}))
        check(f"owning {d!r} {'overlaps' if want else 'does not overlap'} {g!r}, in either order", (rc != 0, rc2 != 0) == (want, want) and "cannot" not in o, o)
    (r / "loop").symlink_to("loop"); rc, o = tool("ownership", j(Path(td) / "o.json", {"tasks": [{**two[0], "paths": ["loop"]}, {**two[1], "paths": ["src/**/*.rs"]}]})); check("a link that cannot be followed may lead anywhere", rc != 0 and "conflicts" in o, o); (r / "loop").unlink()
    c = Path(td) / "ci.json"; row = lambda n, b: {"name": n, "bucket": b, "head_sha": "a" * 40}
    rc, o = tool("ci-classify", j(c, {"required": ["T"], "pr_head_sha": "a" * 40, "checks": [row("T", "pass"), row("Audit", "fail"), row("Docs", "skipping")]}))
    check("a failing check that is not required is named, without changing the verdict", rc == 0 and "not passing: Audit" in o, o)

print()
print("--- what the tool must not do, and must not claim: git's index, empty evidence, mistakes in the call ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td); ev = Path(td) / "ev"; f = Path(td) / "f.json"
    (r / "test_x.py").write_text("import unittest\nclass T(unittest.TestCase):\n    def test_a(self): self.fail()\n"); (r / "in").mkdir(); (r / "in/d.md").write_text("one\n")
    sh(r, "add", "-A"); sh(r, "commit", "-qm", "more"); index = r / ".git/index"
    def touched(*args):
        os.utime(r / "a.txt", (time.time() + 5, time.time() + 5)); before = (index.read_bytes(), index.stat().st_mtime_ns); tool(*args)
        return before != (index.read_bytes(), index.stat().st_mtime_ns)
    wrote = [a[0] for a in (("scope", "--repo", str(r), "--allow", "x"), ("frame", "snapshot", "--repo", str(r), "--out", str(f)), ("frame", "check", str(f)),
             ("record", "run", "--task", "i", "--out", str(ev), "--cwd", str(r), "--", "true"), ("record", "check", str(ev / "i.1.json")),
             ("config", "snapshot", "--repo", str(r), "--provider", "claude")) if touched(*a)]
    check("no command writes to the repository's index, not even a file time", not wrote, wrote)
    # Staged and edited again within one second, at the same length: git sees the edit only because the index is not newer than the
    # file, so the private copy must keep the original's time.
    for _ in range(20):
        (r / "a.txt").write_text("uno\n"); sh(r, "add", "a.txt"); (r / "a.txt").write_text("dos\n")
        if int(index.stat().st_mtime) == int((r / "a.txt").stat().st_mtime) == int((r / "a.txt").stat().st_ctime):
            break
    time.sleep(1.1); seen = _m.git(r, "diff", "--name-only"); check("an edit made in the same second as the index is seen through its private copy", seen == "a.txt\n", seen)
    sh(r, "reset", "-q", "--hard")

    def rec(task, *cmd, extra=()):
        return tool("record", "run", "--task", task, "--out", str(ev), "--cwd", str(r), *extra, "--", *cmd)
    rc, o = rec("quiet", sys.executable, "-B", "test_x.py"); rc2, o2 = tool("record", "check", str(ev / "quiet.1.json"))
    check("a test file that runs nothing is not passed off as tests: acceptance says none was seen", "No test summary was seen" in o and "No test summary was seen" in o2, o + o2)
    rc, o = rec("some", "echo", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out"); check("...and is silent about it when tests were seen", rc == 0 and "No test summary" not in o, o)
    missed = [c for c in ('cargo --locked test --no-run', 'cargo --manifest-path x/Cargo.toml test', 'just test', 'npm run test > log', 'make clean test', 'make V=1 test', 'cargo miri test', 'cargo -Zfoo test', 'cargo llvm-cov --workspace nextest', 'just lint test', 'pnpm -w test', 'npm -w ui test', 'timeout 60 make test', 'nohup make test', 'timeout -s KILL 60 make test', 'env -u FOO make test', 'stdbuf -oL make test', 'xargs make test', 'ssh h make test', "ssh h 'cd x; make test'", 'docker compose run web make test', "sh -c 'make test'", 'out=`make test`', 'echo "$(make test)"', 'A=$(foo bar) make test', 'make X=$(nproc) test', 'case a in a) make test;; esac', 'echo "$(case a in a) make test;; esac)"', 'x="$(case a in\n b) :;; a) make test;; esac)"', "make -C 'a b' test", 'make >log test', 'make 2>&1 test', "make 'test'", 'make -j test', 'echo make test | sh', 'git bisect run make test', 'eval "eval "make test -s""', 'npm run-script test', 'npm t', 'npm --loglevel error test', 'yarn workspaces foreach -A run test', 'pnpm recursive test', "make CFLAGS='-O2 -g' test", 'make CFLAGS="-O2 -g" test', 'make X=$HOME test', '{ make test; }', 'while make test; do :; done', 'sudo -u ci make test', 'nice -n 5 make test', 'timeout -k 5 60 make test', "A='b c' make test", 'cd x && CI=1 make test', '/usr/bin/make -j 4 test', 'yarn --cwd web run test', 'npm --prefix web test', 'pnpm --filter ui test', 'yarn workspace ui test', 'cd x && cargo +nightly nextest run', 'make -C x test', 'CARGO_TARGET_DIR=/tmp/cargo-target cargo test --workspace', 'CARGO_HOME=$HOME/.cargo cargo test', 'flock /p/cargo.lock cargo test', 'npm_config_cache=/tmp/npm npm test', 'npm exec -- npm test', "cat <<'EOF' > notes\ntest that this doesn't regress\nEOF\nmake test", "echo $'it\\'s'; make test", "bash -c $'npm test'", 'echo done # C:\\\nmake test', 'make -f <(echo all) test', '"$(command -v cargo)" test', 'bash -c cargo\\ test', 'make $(echo test)', 'ls() { make test; }; ls', "bash <<< 'cargo test'", 'make -d test', 'make {build,test}', 'T=test; make $T', 'for t in lint test; do make $t; done', 'make te\\\nst', 'ma\\\nke test', "$'make' test", "bash -c $'cd .\\nmake test'", "printf 'lint\\ntest\\n' | xargs make", 'make ${T:-test}', 'cargo watch -x test', 'npm it', "cargo $'\\ntest'")
              if not _m.looks_like_tests(["bash", "-c", c])] + [c for c in (['flock', 'L', '-c', 'make test'], ['script', '-qc', 'make test', '/dev/null'], ['env', '-S', 'cargo test'], ['npm', 't'], ['cargo', 't']) if not _m.looks_like_tests(c)]
    wrong = [c for c in ('make test/unit', 'cargo build --test-threads', 'make all | tee test.log', 'cargo run --bin test-server', 'cat test/x', 'cargo clippy --all-targets -- -D warnings', 'cargo build --features test-utils', 'make -C test/x all', 'python3 scripts/check-truth.py') if _m.looks_like_tests(["bash", "-c", c])]
    check("a command that mentions a test is known as one however it is written, and other words are not", not missed and not wrong, (missed, wrong))
    arg = [c for c in (["bash", "-c", 'args=(test -w packages/foo); npm "${args[@]}"'], ["bash", "-c", "args=(\n  test -r --workspace\n)\ncargo \"${args[@]}\""], ["bash", "-c", "xargs npm <<EOF\ntest -w packages/foo\nEOF"],
                       ["ssh", "host", "npm", "test -w packages/foo"], ["bash", "-c", "cargo $1", "_", "test -r --workspace"], ["bash", "-c", "make -C ./to-do test -s all"], ["bash", "-c", "make do test -s all"],
                       ["bash", "-c", "make V=a\\& test -s all"], ["bash", "-c", 'make "${T-test}"'], ["bash", "-c", "npm run ${1-test}"], ["bash", "-c", "cargo ${1:-t}"], ["bash", "-c", "cargo ${1-t}"], ["bash", "-c", "make ${x/y/test}"],
                       ["npm", "sit"], ["npm", "tes"], ["npm", "clean-install-test"], ["npm", "install-ci-test"], ["npm", "ts"], ["bash", "-c", "unittest-parallel -q"], ["py.test", "-q"], ["make", "./test"],
                       ["make", "test", "-n"], ["bash", "-c", "make \\\ntest -n x"], ["bash", "-c", "test -n \"$(make test)\""]) if not _m.looks_like_tests(c)]
    check("the word counts wherever it stands: as an argument, in an array, a here-document, a default value or a short form", not arg, arg)
    quiet = ("bash", "-c", "true cargo clippy --features test"); rc, o = rec("mention", *quiet); rc2, o2 = rec("declared", *quiet, extra=("--runs-no-tests",)); rc3, o3 = tool("record", "check", str(ev / "declared.1.json"))
    check("a command that only mentions a test is refused, and told how to say so", rc == 5 and "--runs-no-tests" in o, o)
    check("...and accepted with that word, which the record repeats", rc2 == 0 and "declared that the command runs no tests" in o2 and rc3 == 0 and "declared that the command runs no tests" in o3, o2 + o3)
    rc, o = rec("declared-fail", "bash", "-c", "echo 'test result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out'", extra=("--runs-no-tests",)); check("...but it hides no failure that the log shows", rc == 5, o)
    d = json.loads((ev / "mention.1.json").read_text()); d["runs_no_tests"] = True; (ev / "forged.json").write_text(json.dumps(d)); rc, o = tool("record", "check", str(ev / "forged.json")); check("the word added to a record afterwards is found", rc == 5 and "INCONSISTENT" in o, o)
    log = (ev / "declared.1.log").read_text(); d = json.loads((ev / "declared.1.json").read_text()); d["runs_no_tests"] = False; d["accepted"] = False; d["command"] = ["bash", "-c", "true"]
    flag = next(f for f in json.loads((ev / "mention.1.json").read_text())["flags"] if f.startswith("vacuous")); d["flags"] = [flag]; d["self_digest"] = _m.self_digest(d)
    check("a record that an earlier, stricter version refused is not called contradictory", _m.record_consistency_problems(d, log) == [], _m.record_consistency_problems(d, log))
    for desc, args, want in (
            ("a marker too long to be checked later", ("record", "run", "--task", "m", "--out", str(ev), "--cwd", str(r), "--expect-marker", "a" * 401, "--", "touch", str(Path(td) / "ran")), "401 characters"),
            ("a marker that is no regular expression", ("record", "run", "--task", "m", "--out", str(ev), "--cwd", str(r), "--expect-marker", "foo(bar", "--", "touch", str(Path(td) / "ran")), "not a regular expression"),
            ("a command that does not exist", ("record", "run", "--task", "n", "--out", str(ev), "--cwd", str(r), "--", "no-such-command-x"), "cannot be started"),
            ("a task name with a slash", ("record", "run", "--task", "fix/a", "--out", str(ev), "--cwd", str(r), "--", "true"), "--task"),
            ("a repository that is not there", ("frame", "snapshot", "--repo", str(r / "nosuch")), "nosuch"), ("a directory that is no repository", ("frame", "snapshot", "--repo", td), "git"),
            ("an authorization file that is not there", ("frame", "snapshot", "--repo", str(r), "--authorization-file", td + "/none"), "none"),
            ("an unknown user's home", ("config", "snapshot", "--repo", str(r), "--provider", "claude", "--user-file", "~nosuchuser/CLAUDE.md"), "home"),
            ("an output directory that is not there", ("config", "snapshot", "--repo", str(r), "--provider", "claude", "--out", td + "/no/c.json"), "no/c.json")):
        rc, o = tool(*args); check(f"{desc} is an error (rc 2) that says so, not a traceback", rc == 2 and want in o and "Traceback" not in o, (rc, o))
    check("...a bad marker stops the run before the command starts, and a failed start leaves no log", not (Path(td) / "ran").exists() and not (ev / "n.1.log").exists())
    rc, o = rec("anchor", "printf", "a\\nb ok\\nc\\n", extra=("--expect-marker", "^b ok$")); check("a marker that would match one line is refused with the way to say so", rc == 5 and "(?m)" in o, o)
    for desc, args in (("record run", ("record", "run", "--task", "t", "--out", str(r / "evid"), "--cwd", str(r), "--", "true")), ("frame snapshot", ("frame", "snapshot", "--repo", str(r), "--out", str(r / "fr.json"))),
                       ("review bind", ("review", "bind", "--repo", str(r), "--reviewer", "x", "--author", "y", "--out", str(r / "rv.json")))):
        rc, o = tool(*args); check(f"{desc}: writing evidence into the tree it describes is refused", rc == 2 and "inside the checkout" in o and not sh(r, "status", "--porcelain"), (rc, o))
    (r / ".gitignore").write_text("evid/\n"); sh(r, "add", "-A"); sh(r, "commit", "-qm", "ignore")
    rc, o = tool("record", "run", "--task", "t", "--out", str(r / "evid"), "--cwd", str(r), "--", "true"); check("...unless git ignores the place", rc == 0, o)
    odd = os.fsencode(r) + b"/caf\xe9.txt"; open(odd, "wb").close()
    rcs = [tool("scope", "--repo", str(r), "--allow", "x"), tool("frame", "snapshot", "--repo", str(r), "--out", str(f)), tool("frame", "check", str(f))]
    check("a file name that is not UTF-8 is handled like any other", [x[0] for x in rcs] == [7, 0, 0], rcs)
    os.unlink(odd); d = Path(td) / "sealed"; d.mkdir(); (d / "a").write_text("x"); tool("seal", "create", str(d)); open(os.fsencode(d) + b"/caf\xe9", "wb").close()
    rc, o = tool("seal", "verify", str(d)); check("...and in a sealed directory it is reported as extra", rc == 10 and "extra" in o, (rc, o))
    (r / ".gitignore").write_text("*.log\n"); sh(r, "add", "-A"); sh(r, "commit", "-qm", "logs"); rc, o = tool("record", "run", "--task", "t", "--out", str(r / "here"), "--cwd", str(r), "--", "true")
    check("a place where git ignores the log but not the record is refused too", rc == 2 and not (r / "here").exists(), (rc, o))
    (r / "in/d.md").write_text("two\n"); got = {p: tool("scope", "--repo", str(r), "--allow", p)[0] for p in ("in/", "./in/**", "./in/d.md", "in", "./x", "x/")}
    check("scope: `dir/` and a leading `./` mean what they say", got == {"in/": 0, "./in/**": 0, "./in/d.md": 0, "in": 7, "./x": 7, "x/": 7}, got)
    (r / "new.txt").write_text("n\n"); sh(r, "add", "new.txt"); how = [x["recovery"] for x in json.loads(tool("scope", "--repo", str(r), "--allow", "in/")[1])["out_of_scope"]][0]
    check("scope: the advice for a newly added file is to preserve it", " diff " in how and "--cached" in how, how)
    (r / "new.txt").unlink(); how = [x["recovery"] for x in json.loads(tool("scope", "--repo", str(r), "--allow", "in/")[1])["out_of_scope"]][0]
    check("scope: added and gone again: the advice is to save what the index still has", "--cached" in how and "untracked" not in how, how)
    g = Path(td) / "gone"; sh(r, "worktree", "add", "-q", str(g), "-b", "g"); tool("record", "run", "--task", "g", "--out", str(ev), "--cwd", str(g), "--", "true")
    tool("review", "bind", "--repo", str(g), "--reviewer", "x", "--author", "y", "--out", str(Path(td) / "g.json")); sh(r, "worktree", "remove", str(g))
    got = [tool("record", "check", str(ev / "g.1.json")), tool("review", "check", str(Path(td) / "g.json"))]; check("a record or review of a worktree that is gone is STALE", all(x[0] == 3 and "no longer exists" in x[1] for x in got), got)
P = lambda log: (lambda t: (t["suites"], t["passed"], t["failed"], t["any_suite_failed"]))(_m.parse_tests(log))
check("pytest counts with a word before them are read, and another program's `12 files in 0.5s` is not a test run",
      (P("2 passed, 3 subtests passed in 0.02s"), P("1 failed, 1 passed, 2 subtests failed in 0.1s"), P("12 files in 0.5s"), P("no tests ran in 0.01s"), P("0 errors found in 0.5s"), P("3 errors fixed in 0.5s"), P("=== 1 warning in 0.01s ===")) == ((1, 5, 0, False), (1, 1, 3, True), (0, 0, 0, False), (1, 0, 0, False), (0, 0, 0, False), (0, 0, 0, False), (1, 0, 0, False)))
with tempfile.TemporaryDirectory() as td:
    r = repo(td); ev = Path(td) / "ev"; tool("record", "run", "--task", "o", "--out", str(ev), "--cwd", str(r), "--", "bash", "-c", "true || npm test"); f = ev / "o.1.json"; d = json.loads(f.read_text())
    d["flags"] = []; d["accepted"] = True; d["self_digest"] = _m.self_digest(d); f.write_text(json.dumps(d)); rc, o = tool("record", "check", str(f))
    check("a record from before a rule was made stricter is told so, not called contradictory", rc == 5 and "NOT ACCEPTED by the present rules" in o and "earlier version" in o, (rc, o))
check("nextest: `exec failed` and `timed out` are failures", (P("  Summary [ 0.5s] 3 tests run: 2 passed, 1 exec failed, 0 skipped")[2:], P("  Summary [ 0.5s] 3 tests run: 2 passed, 1 timed out, 0 skipped")[2:]) == ((1, True), (1, True)))
check("ci-classify: a pass whose state says otherwise is not a pass",
      [_m.classify_ci({"required": ["T"], "pr_head_sha": "a", "checks": [{"name": "T", "bucket": "pass", "state": x, "head_sha": "a"}]})["verdict"] for x in ("SKIPPED", "SUCCESS", None)] == ["UNKNOWN", "PASS_ALL", "PASS_ALL"])

print()
print("--- sessions, reviews and identities: say what is not known ---")
with tempfile.TemporaryDirectory() as td:
    r = repo(td); w = str(r)
    x = by(S([{"id": "a", "host": "far", "worktree": "/w"}, {"id": "b", "host": "10.1.2.3", "worktree": "/w"}])); check("a name and an address may be one machine: a possible conflict", "possible_conflict" in x["a"], x)
    x = by(S([{"id": "a", "host": "ann@far", "worktree": "/w"}, {"id": "b", "host": "far", "worktree": "/w"}])); check("`user@host` names the host", "conflict" in x["a"], x)
    for how in ({"last_seen": 1}, {"ended": "abnormal"}, {"registration": "failed"}, {"registration": None, "source_reachable": False}):
        x = by(S([{"id": "a", "host": "dev", "worktree": w}, {"id": "b", "host": "dev", "worktree": w, **how}]))
        check(f"a session that is {x['b']['state']} may still hold its worktree: a possible conflict that names its state", "conflict" not in x["a"] and any(x["b"]["state"] in p for p in x["a"].get("possible_conflict", [])), x)
    x = by(S([{"id": "a", "host": "dev", "worktree": w}, {"id": "b", "host": "dev", "worktree": w, "ended": "clean"}])); check("...one that ended cleanly does not", "possible_conflict" not in x["a"] and "conflict" not in x["a"], x)
    x = by(S([{"id": "a", "host": "dev", "worktree": w, "ended": "abnormal"}, {"id": "b", "host": "dev", "worktree": w, "resumed_from": "a"}])); check("...nor does one that was interrupted and is resumed by the other", "possible_conflict" not in x["b"], x)
    x = by(S([{"id": "a", "host": "dev", "worktree": w, "ended": "abnormal", "resumed_from": "c"}, {"id": "b", "host": "dev", "worktree": w, "ended": "abnormal", "resumed_from": "a"}, {"id": "c", "host": "dev", "worktree": w, "resumed_from": "b"}])); check("...nor through a chain of them, even one that runs in a circle", "possible_conflict" not in x["c"], x)
    (Path(td) / "ln").symlink_to(r); full = S([{"id": "a", "host": "dev.example.org", "worktree": w}, {"id": "b", "host": "dev.example.org", "worktree": td + "/ln\n"}], here="dev.example.org", machine="dev"); check("the full name of this machine is this machine", all("conflict" in s for s in full), full)
    x = by(S([{"id": "a", "host": "dev"}])); check("a live session without a worktree is said to be uncheckable", "no worktree" in str(x["a"].get("uncertainty")), x)
    x = by(S([{"id": "a", "host": "dev", "worktree": w}], machine="laptop")); check("an observation made on another machine is not resolved on this one", x["a"]["worktree_identity"]["resolution"] == "remote-unresolved" and "other than" in str(x["a"]["uncertainty"]), x)
    x = by(S([{"id": "a", "host": "dev", "registration": "failed", "observed": True, "last_seen": 1}])); check("an old observation gives its age", "last seen 9999s ago" in x["a"]["why"], x)
    pair = lambda p, q: "possible_conflict" in by(S([{"id": "a", "host": "far", "user": "u", "worktree": p}, {"id": "b", "host": "far", "user": "u", "worktree": q}]))["a"]
    got = [(p, q) for p, q in (("~/icn/", "icn"), ("~/icn", "./icn"), (".", "/srv/icn"), (".", "~/icn"), ("/srv/icn", "/srv/icn/crates"), ("~/icn", "~/icn/docs"), ("~", "/home/u")) if not pair(p, q)]
    check("on another host, spellings that may be one directory are possible conflicts", not got, got)
    got = [(p, q) for p, q in (("/srv/a", "/srv/b"), ("/srv/icn", "/srv/icn2"), ("~/a", "/home/u/b"), ("./a", "b")) if pair(p, q)]; check("...and unrelated ones are not", not got, got)
    base = {"id": "a", "host": "h"}; doc = lambda **k: tool("session-state", str((Path(td) / "s.json").write_text(json.dumps({"now": 1000, "this_host": "h", "sessions": [{**base, **k}]})) and Path(td) / "s.json"))[0]
    got = {k: doc(**{k: v}) for k, v in (("ended", "crashed"), ("observed", "no"), ("registration", "OK"), ("source_reachable", "false"))}; got["observed 1"] = doc(observed=1)
    check("a word the tool does not know is an error, not `nothing known`", set(got.values()) == {2} and doc(ended=None, observed=False, registration="failed") == 0, got)

    v = Path(td) / "v.json"; bind = lambda who, by_: tool("review", "bind", "--repo", w, "--out", str(v), "--reviewer", who, "--author", by_)
    bind("@ann", "ann"); rc, o = tool("review", "check", str(v)); check("`@ann` and `ann` are one name", rc == 5, o)
    (r / "a.txt").write_text("dirty\n"); bind("x", "y"); rc, o = tool("review", "check", str(v)); check("a review of uncommitted changes is not a review of the head", rc == 11 and "PLUS uncommitted" in o, (rc, o)); sh(r, "checkout", "-q", "--", "a.txt")
    idf = Path(td) / "id.json"; ids = lambda **k: tool("identity", "snapshot", "--repo", w, "--out", str(idf), *sum(([f"--{n}", k.get(n, "x")] for n in ("session", "scope", "owner", "evidence", "state")), []))
    check("an empty field is refused when the identity is made", ids(session="")[0] == 2 and ids()[0] == 0); good = json.loads(idf.read_text())
    got = {str(k): tool("identity", "check", str((idf.write_text(json.dumps({**good, **k})), idf)[1]))[0] for k in ({}, {"commit": "a" * 64}, {"commit": "a" * 41}, {"owner": "  "}, {"git_dir": 7}, {"last_observed": "2999-01-01T00:00:00Z"})}
    check("identity check: SHA-256 ids are ids; blank fields, a wrong git_dir and a time to come are not", list(got.values()) == [0, 0, 5, 5, 5, 5], got)
    life = lambda d: tool("lifecycle", str((v.write_text(json.dumps(d)), v)[1]))[0]; check("lifecycle: a misspelt flag is an error", (life({"change_exist": True}), life({"change_exists": True, "note": "n"})) == (2, 0))

print()
print("--- config: every place an instruction can come from is read or named as unread ---")
with tempfile.TemporaryDirectory() as td:
    n = 0
    def cfg(prepare, change, *args, provider="claude", require=(), snap=(), cwd=None):
        """(rc, output) of `config check` after `change`, on a fresh checkout made ready by `prepare`."""
        global n
        n += 1; top = Path(td) / str(n); top.mkdir(); r = repo(str(top)); (r / "CLAUDE.md").write_text("root\n"); prepare(r); c = top / "c.json"
        rc, o = tool("config", "snapshot", "--repo", str(r), "--out", str(c), "--provider", provider, *snap, cwd=r); assert rc == 0, o
        change(r); return tool("config", "check", str(c), *sum((["--require", x] for x in require), []), "--declared-scope-covered-only", cwd=cwd)
    def put(path, text="one\n"):
        return lambda r: ((r / path).parent.mkdir(parents=True, exist_ok=True), (r / path).write_text(text))
    def both(*fs):
        return lambda r: [f(r) for f in fs]
    def clone(path):
        return lambda r: ((r / path).mkdir(), sh(r / path, "init", "-q", "."), (r / path / "f").write_text("f"), sh(r / path, "add", "-A"), sh(r / path, "commit", "-qm", "i"))
    nothing = lambda r: None
    rc, o = cfg(nothing, nothing, require=("memory-index",), snap=("--user-file", td + "/typo/MEMORY.md")); check("a memory index that is not there is not covered", rc == 6, o)
    for desc, ready, change in (
            ("in a nested repository", clone("vendor"), put("vendor/CLAUDE.md")), ("GEMINI.md", put("GEMINI.md"), put("GEMINI.md", "two")), (".cursorrules", nothing, put(".cursorrules")),
            ("copilot-instructions.md", put(".github/copilot-instructions.md"), put(".github/copilot-instructions.md", "two")), (".github/instructions", nothing, put(".github/instructions/r.md")),
            ("in a skill of a nested repository", both(clone("vendor"), put("vendor/.claude/skills/x/SKILL.md")), put("vendor/.claude/skills/x/SKILL.md", "two")),
            ("in a linked skill tree further down", both(put("shared/s/SKILL.md"), put("pkg/.claude/x"), lambda r: (r / "pkg/.claude/skills").symlink_to("../../shared")), put("shared/s/SKILL.md", "two")),
            ("in the second of two imports without a space between", both(put("CLAUDE.md", "|@docs/a.md|@docs/b.md|\n"), put("docs/a.md"), put("docs/b.md")), put("docs/b.md", "two")),
            ("in an import under a scoped name", both(put("CLAUDE.md", "@node_modules/@x/y.md, and @docs/a.md\n"), put("node_modules/@x/y.md"), put("docs/a.md")), put("node_modules/@x/y.md", "two")),
            ("in a submodule that is not initialised but holds files", both(clone("vendor"), lambda r: (sh(r, "add", "vendor"), sh(r, "commit", "-qm", "sub"), (r / "vendor/.git").rename(r.parent / "kept"))), put("vendor/CLAUDE.md")),
            ("in a skill below a linked pkg/.claude", both(put("shared/skills/s/SKILL.md"), put("pkg/x"), lambda r: (r / "pkg/.claude").symlink_to("../shared")), put("shared/skills/s/SKILL.md", "two")),
            ("in a skill below a linked directory outside the checkout", both(lambda r: (r.parent / "ext/.claude/skills/s").mkdir(parents=True), put("../ext/.claude/skills/s/SKILL.md"), lambda r: (r / "pkg").symlink_to("../ext")), put("../ext/.claude/skills/s/SKILL.md", "two")),
            ("in a hook behind two links outside the checkout", both(lambda r: (r.parent / "e1").mkdir(), lambda r: (r.parent / "e2/hooks").mkdir(parents=True), put("../e2/hooks/h.sh"), lambda r: (r.parent / "e1/.claude").symlink_to("../e2"), lambda r: (r / "pkg").symlink_to("../e1")), put("../e2/hooks/h.sh", "two")),
            ("in a skill behind a link that leaves the checkout and one that returns", both(put("shared/skills/s/SKILL.md"), lambda r: (r.parent / "e3").mkdir(), lambda r: (r.parent / "e3/.claude").symlink_to(r / "shared"), lambda r: (r / "pkg").symlink_to("../e3")), put("shared/skills/s/SKILL.md", "two")),
            ("in an import under a scoped name in a table", both(put("CLAUDE.md", "|@node_modules/@x/y.md|@docs/a.md|\n"), put("node_modules/@x/y.md"), put("docs/a.md")), put("node_modules/@x/y.md", "two")),
            ("in a skill behind a link whose .claude is a link to its own directory", both(lambda r: (r.parent / "e4/skills/s").mkdir(parents=True), put("../e4/skills/s/SKILL.md"), lambda r: (r.parent / "e4/.claude").symlink_to("."), lambda r: (r / "pkg").symlink_to("../e4")), put("../e4/skills/s/SKILL.md", "two")),
            ("in an import next to a linked file that is itself imported", both(put("CLAUDE.md", "@alias.md\n"), put("docs/shared.md", "@local.md\n"), put("local.md"), lambda r: (r / "alias.md").symlink_to("docs/shared.md")), put("local.md", "two")),
            ("in an import next to the target of a linked file that is imported", both(put("CLAUDE.md", "@alias.md\n"), put("docs/shared.md", "@local.md\n"), put("docs/local.md"), lambda r: (r / "alias.md").symlink_to("docs/shared.md")), put("docs/local.md", "two")),
            ("in an import whose name holds an `@` after a dash", both(put("CLAUDE.md", "see @docs/api-@v1.md now\n"), put("docs/api-@v1.md")), put("docs/api-@v1.md", "two")),
            ("in such an import between others", both(put("CLAUDE.md", "a.md|@b.md|@docs/api-@v1.md|\n"), put("b.md"), put("docs/api-@v1.md")), put("docs/api-@v1.md", "two")),
            ("in an import whose name holds a space and an `@`", both(put("CLAUDE.md", "@docs/my\\ @rules.md\n"), put("docs/my @rules.md")), put("docs/my @rules.md", "two")),
            ("in the last of 40 imports of a linked file", both(put("CLAUDE.md", "@alias.md\n"), put("docs/shared.md", "".join(f"@l{i}.md\n" for i in range(10, 50))), *(put(f"docs/l{i}.md") for i in range(10, 50)), lambda r: (r / "alias.md").symlink_to("docs/shared.md")), put("docs/l49.md", "two")),
            ("a skill further down", put("pkg/.claude/skills/x/SKILL.md"), put("pkg/.claude/skills/x/SKILL.md", "two")), ("a rule added further down", nothing, put("pkg/.claude/rules/x.md")),
            ("an import with a space in its name", both(put("CLAUDE.md", "see @docs/my\\ rules.md now\n"), put("docs/my rules.md")), put("docs/my rules.md", "two")),
            ("an import named c++.md", both(put("CLAUDE.md", "see @docs/c++.md.\n"), put("docs/c++.md")), put("docs/c++.md", "two")),
            ("an import followed by punctuation", both(put("CLAUDE.md", "(see @docs/a.md), and\n"), put("docs/a.md")), put("docs/a.md", "two")),
            ("an import inside a rule", both(put(".claude/rules/r.md", "@../../docs/a.md\n"), put("docs/a.md")), put("docs/a.md", "two")),
            ("an import next to what a linked CLAUDE.md leads to", both(put("shared/c.md", "@extra.md\n"), put("shared/extra.md"), lambda r: ((r / "CLAUDE.md").unlink(), (r / "CLAUDE.md").symlink_to("shared/c.md"))), put("shared/extra.md", "two"))):
        rc, o = cfg(ready, change); check(f"config: a change is seen {desc}", rc == 3, (rc, o)); rc, o = cfg(ready, nothing); check(f"config: ...and none is reported without one ({desc})", rc == 0, (rc, o))
    behind = both(lambda r: (r.parent / "ext2/rules").mkdir(parents=True), put("../ext2/rules/r.md", "@../a.md\n"), put("../ext2/a.md"), lambda r: (r / ".claude").symlink_to("../ext2"))
    rc, o = cfg(behind, nothing, require=("imports",)); check("config: an import outside the checkout, in a rule behind a linked .claude, is not called covered", rc == 6 and "imports" in o, (rc, o))
    shut = lambda r: ((r.parent / "shut").mkdir(), (r.parent / "shut/x.md").write_text("x"), (r / ".claude/rules/secret-token.md").symlink_to(r.parent / "shut/x.md"), (r.parent / "shut").chmod(0))
    rc, o = cfg(both(put(".claude/rules/r.md", "@../../docs/a.md\n"), put("docs/a.md"), shut), put("docs/a.md", "two"), require=("imports",)); check("config: a rule that must not be opened does not hide the imports of the others", rc == 3, (rc, o))
    many = lambda r: ((r.parent / "many").mkdir(), [(r.parent / "many" / str(i)).write_text("") for i in range(30)], (r / "pkg").symlink_to("../many"))
    ext = both(lambda r: (r.parent / "ext/.claude/skills/s").mkdir(parents=True), put("../ext/.claude/skills/s/SKILL.md"), lambda r: (r / "pkg").symlink_to("../ext"))
    if os.geteuid() != 0:       # root can list every directory
        rc, o = cfg(ext, lambda r: ((r.parent / "ext/shut").mkdir(), (r.parent / "ext/shut").chmod(0))); check("config: a directory behind a link that cannot be listed any more is unknown, not a change", rc == 6, (rc, o))
    rc, o = cfg(both(lambda r: (r / "mod").mkdir(), put("mod/x"), lambda r: (sh(r, "add", "-A"), sh(r, "commit", "-qm", "mod"), (r / "mod/x").unlink(), (r / "mod").rmdir(), (r / "mod").write_text("a file"))), nothing); check("config: a tracked directory that is a file now is no obstacle", rc == 0, (rc, o))
    import time as _t; t0 = _t.monotonic(); _m.looks_like_tests(["bash", "-c", "cargo" + " -Z=a" * 40 + " build"]); [_m.looks_like_tests(["bash", "-c", "test " + (u * 50000)[:50000] + " build"]) for u in ("npm -w ", ";time 5", "A=(", "cargo-", "npm -a ", "make a ", "\\a", "$(", "'\"", "\"$(", "`")]; check("hostile command lines are read in no time", _t.monotonic() - t0 < 2, _t.monotonic() - t0)
    top = Path(td) / "limit"; top.mkdir(); r = repo(str(top)); many(r); _m.LINKED_LIMIT, was = 5, _m.LINKED_LIMIT; got = _m.config_identity(r, "claude", [])["surfaces"]; _m.LINKED_LIMIT = was
    check("config: beyond the limit of linked entries every surface that is looked for there is partial", all(got[k] == "partial" for k in ("instruction-files", "prompt-trees", "hook-scripts", "imports")), got)
    rc, o = cfg(put("CLAUDE.md", "x" * (1 << 20) + "\n@late.md\n"), nothing, require=("imports",)); check("config: an instruction file too long to be scanned whole leaves imports uncovered", rc == 6 and "imports" in o, (rc, o[-300:]))
    broken = both(clone("vendor"), put("vendor/.git/index", "not an index"))
    rc, o = cfg(broken, nothing); check("config: a nested repository that git cannot read makes sameness unknown", rc == 6, (rc, o))
    top = Path(td) / "hollow"; top.mkdir(); r = repo(str(top)); clone("vendor")(r); sh(r, "add", "vendor"); (r / "vendor/.git").rename(top / "kept"); (r / "vendor/.git").mkdir(); (r / "vendor/CLAUDE.md").write_text("x")
    names = _m._every_name(r, un := [])[0]; rc, o = tool("config", "snapshot", "--repo", str(r), "--provider", "claude")
    check("config: a submodule whose .git is empty is read from disk, not looked up in the outer repository for ever; git's own refusal is an error", "vendor/CLAUDE.md" in names and rc == 2 and "vendor/.git" in o, (names, un, rc, o))
    top = Path(td) / "who"; top.mkdir(); r = repo(str(top)); (r / "CLAUDE.md").write_text("ask @~nobody5/x.md\n"); c = top / "c.json"; tool("config", "snapshot", "--repo", str(r), "--out", str(c), "--provider", "claude")
    got = [tool("config", "check", str(c), cwd=d)[0] for d in (r, Path("/"))]; check("config: an import from an unknown user's home is unknown, from whatever directory", got == [6, 6], got)
    d = json.loads(c.read_text()); c.write_text(json.dumps({**d, "schema": "icn-config-identity/2"})); rc, o = tool("config", "check", str(c)); check("config: a record of an earlier version says to take a new one", rc == 2 and "new snapshot" in o, o)
    big = lambda r: [(r / "vendor/target").mkdir()] + [(r / f"vendor/target/{i}").touch() for i in range(300)]
    rc, o = cfg(both(clone("vendor"), put("vendor/z/CLAUDE.md"), lambda r: (r / "vendor/.gitignore").write_text("target/")), big); check("config: a build in a nested repository is not a change of configuration", rc == 0, (rc, o))
    def linked(r):
        out = r.parent / "outside"; (out / "deep").mkdir(parents=True); (out / "deep/CLAUDE.md").write_text("x"); (r / "ln").symlink_to(out)
    top = Path(td) / "lim"; top.mkdir(); r = repo(str(top)); linked(r); c = top / "c.json"
    tool("config", "snapshot", "--repo", str(r), "--out", str(c), "--provider", "claude"); d = json.loads(c.read_text()); d["instruction_files"] = {"(linked directories)": "count-limit"}; c.write_text(json.dumps(d))
    rc, o = tool("config", "check", str(c)); check("config: a limit reached on one side is `unknown`, not a change", rc == 6 and "beyond the number" in o, (rc, o))
    rc, o = cfg(nothing, nothing, require=("instruction-files",), provider="somebot"); check("config: of an unknown provider it is not known what it reads", rc == 6, o)
    rc, o = cfg(put("CLAUDE.md", 'paths: "@/*": ["./src/*"], @{x}, @$1, @~{user}\n'), nothing, require=("imports",)); check("config: an `@` that names no file does not make the imports partial", rc == 0, o)
    rc, o = cfg(both(put("CLAUDE.md", "@d/self/x.md\n"), put("d/x.md", "@self/x.md\n"), lambda r: (r / "d/self").symlink_to(".")), nothing, require=("imports",)); check("config: imports through a link to its own directory have no end, and are called partial", rc == 6, (rc, o))
    rc, o = cfg(both(put("CLAUDE.md", "@a/s/x.md\n@link/x.md\n"), put("a/s/x.md", "@../k.md\n"), put("a/k.md", "@w.md\n"), put("w.md", "one\n"), lambda r: (r / "k.md").symlink_to("a/k.md"), lambda r: (r / "link").symlink_to("a/s")), put("w.md", "two\n"))
    check("config: `../` next to a link is another file than next to what it leads to, and both are followed", rc == 3, (rc, o))
    rc, o = cfg(nothing, nothing); check("config: the user's own agents and skills are named as not covered", "user-prompt-trees" in o, o)
    stat_ = ("--stat-surface", "settings=.claude/settings.x"); rc, o = cfg(put(".claude/settings.x", "{}"), nothing, snap=stat_, cwd=Path(td)); rc2, o2 = cfg(put(".claude/settings.x", "{}"), put(".claude/settings.x", "{ }"), snap=stat_, cwd=Path(td))
    check("config: a relative --stat-surface means the same file from any directory", (rc, rc2) == (0, 3), (o, o2))

print("--- a review of the whole tool ---")
with tempfile.TemporaryDirectory() as td:
    def clean_path(name: str) -> str:
        (d := Path(td) / name).mkdir(); return str(repo(str(d)))
    r = Path(clean_path("whole")); (r / "crates/icn-core/src").mkdir(parents=True); (r / "crates/icn-core/src/lib.rs").write_text("x\n"); at = "crates/icn-core/src/lib.rs"
    f = Path(td) / "o.json"; digest = lambda p: hashlib.sha256(p.read_bytes()).hexdigest()

    def two(a: dict, b: dict) -> int:
        f.write_text(json.dumps({"tasks": [{"id": "a", "worktree": str(r), "paths": [], **a}, {"id": "b", "worktree": str(r), "paths": [], **b}]})); return tool("ownership", str(f))[0]
    for pat in ("crates/icn-*/", "crates/*/", "crates/icn-?ore/", "crates/icn-[a-d]ore/", "crates/{icn-*,x}/", "crates/icn-core/"):
        check(f"ownership: {pat} owns what is beneath it", two({"paths": [pat]}, {"paths": [at]}) == 8 and two({"paths": [at]}, {"paths": [pat]}) == 8)
    check("ownership: a wildcard with a final slash does not own what lies elsewhere", two({"paths": ["crates/icn-*/"]}, {"paths": ["docs/x.md", "crates/other/x"]}) == 0)
    for a, b, want in (("target", "./target", 8), ("target", f"{r}/target", 8), ("target", "target2", 0), ("target", None, 0)):
        check(f"ownership: cargo targets {a} and {str(b).replace(str(r), '<worktree>')} give {want}", two({"cargo_target": a}, {"cargo_target": b}) == want)

    r2 = Path(clean_path("split")); sh(r2, "config", "core.hooksPath", str(r2 / ".git/hooks")); hook = r2 / ".git/hooks/post-index-change"
    hook.parent.mkdir(exist_ok=True); hook.write_text(f"#!/bin/sh\necho x >> {td}/HOOKED\n"); hook.chmod(0o755)
    sh(r2, "config", "core.splitIndex", "true"); sh(r2, "config", "splitIndex.maxPercentChange", "0"); sh(r2, "update-index", "--split-index"); (Path(td) / "HOOKED").unlink(missing_ok=True)
    seen = lambda: sorted((p.name, digest(p)) for p in (r2 / ".git").glob("*index*")); os.utime(r2 / "a.txt", (1_600_000_000,) * 2); was = seen()
    rc, o = tool("frame", "snapshot", "--repo", str(r2)); tool("scope", "--repo", str(r2), "--allow", "a.txt")
    check("a split index: nothing is added beside it, and the repository's hook is not run", was == seen() and not (Path(td) / "HOOKED").exists() and len(was) > 1, (was, seen()))
    check("a split index: a file that was only touched is no edit", rc == 0 and json.loads(o)["tree"]["dirty"] is False, o)
    (r2 / "a.txt").write_text("edited\n"); rc, o = tool("frame", "snapshot", "--repo", str(r2)); check("a split index: an edit is one", json.loads(o)["tree"]["dirty"] is True, o)

    rc, o, rec_ = run_record(r, Path(td) / "ev", sys.executable, "-c", "print('running ' + '9' * 5000 + ' tests')")
    check("record: a number of thousands of digits in the log is no crash", rec_ is not None and "Traceback" not in o and not rec_["accepted"], (rc, o[-300:]))
    for n, digits in enumerate(("0" * 21 + "3", "0" * 5000 + "3", "9" * 4000)):
        rc, o, rec_ = run_record(r, Path(td) / "ev", sys.executable, "-c", f"print('== 1 passed, {digits} failed in 0.1s ==')")
        check(f"record: failures behind many digits are still failures ({n})", rc != 0 and rec_ is not None and not rec_["accepted"] and rec_["tests"]["failed"] > 0, (rc, o[-300:]))
    huge = _m.parse_tests("running 12345678901234567890 tests\n" + LIBTEST.format("12345678901234567890", 0, 0))
    check("record: a number of 20 digits keeps its value", huge["passed"] == huge["ran"] == 12345678901234567890, huge)
    for n, form in enumerate(("-munittest", "-bmunittest", "--test")):
        rc, o = tool("record", "run", "--task", f"m{n}", "--out", str(Path(td) / "ev"), "--cwd", str(r), "--", "/bin/sh", "-c", f": python3 {form}")
        check(f"record: `{form}` mentions a test", rc != 0 and "vacuous" in o, (rc, o))
    tool("record", "run", "--task", "ok", "--out", str(Path(td) / "ev"), "--cwd", str(r), "--", "true"); ok = str(Path(td) / "ev/ok.1.json")
    for v, want in (("abc", 2), ("0", 2), ("-1", 2), ("5", 0)):
        rc, o = tool("record", "check", ok, env={**os.environ, "ICN_EVIDENCE_RECOMPUTE_TIMEOUT": v}); check(f"record check: a time limit of {v} gives {want}", rc == want and "Traceback" not in o, (rc, o))
    tool("config", "snapshot", "--repo", str(r), "--provider", "claude", "--out", str(Path(td) / "c.json")); d = json.loads((Path(td) / "c.json").read_text())
    for v in (None, 5, True, [], {}):
        f.write_text(json.dumps({**d, "provider": v})); rc, o = tool("config", "check", str(f)); check(f"config check: provider {v!r} is an error, not a crash", rc == 2 and "Traceback" not in o, (rc, o))

    B = ["bash", "-o", "pipefail", "-c"]
    for script, want in (("x=$(a | b)", True), ("x=$(a | b; c)", True), ("x=$(a | b;  )", True), ("x=$(a | b\nc)", True), ("x=$(c; a | b)", True), ("x=$(a || b; c)", False), ("x=$( (a | b); c)", True),
                         ("x=$(a | b)$(c | d)", True), ("echo $(a | b)", True), ("x=$(a; (b); c | d)", True), ("x=$(a | (b; c) )", True)):
        check(f"record: {script!r} hides a failure: {want}", _m.masked_pipeline([*B, script]) is want)
    E = ["bash", "-eo", "pipefail", "-c"]
    for shell, script, want in ((B, "a | b; c", True), (B, "a | b\nc", True), (B, "a | b || true", True), (B, "a | b & wait", True), (B, "for x in 1; do a | b; done", True), (B, "x=$(a | b); c", True), (B, 'x="$(a | b)"; c "d"', True), (E, 'x="$(a | b)"; c "d"', True),
                                (B, "a |\n b", False), (B, "a \\\n | b", False), (B, "a |& b", False), (B, "a 2>&1 | b", False), (B, "a | b 2>&1", False), (B, "a | b;\n", False), (B, "c; a | b", False),
                                (B, "(a | b)", True), (B, "a | b && c", False), (B, "a | awk '{print; next}'", False), (B, "a | b # don't\nc # can't", True), (B, "a | b \\'; c; d \\'", True),
                                (E, "a | b; c", False), (E, "a | b\nc", False), (E, "a | b || true", True), (E, "a | b & wait", True),
                                (E, "a | b && c; d", True), (E, "a | b && c\nd", True), (E, "a | b && c", False), (E, "a && b | c; d", False), (E, "(a | b; c) && d", True), (E, "f() { a | b; c; }; f && d", True),
                                (E, "f() { a | b; c; }; x=$(f); echo $x", True), (E, "a | b; c || true", False), (E, "a | b; c && d; e", False), (E, "a | b; c | d || true", True), (E, "a | b; echo 'x || z'", False),
                                (E, "set $'+e'; a | b; c", True), (E, "set +{e,u}; a | b; c", True), (E, "a | b; echo ${x}; c || d", False), (E, 'echo "$(case a in a) x=1;; esac; a | b)"', True),
                                (B, "trap 'exit 0' EXIT; a | b", True), (B, "trap 'rm x' EXIT; a | b", True), (E, "f() { c; exit 0; }\ntrap f EXIT\na | b\nd", True), (B, "trap 'c\nexit 0' EXIT\na | b", True),
                                (E, "x;for y in 1;do a | b;c;done || true", True), (E, "x;if y;then a | b;c;fi || true", True), (E, "s=set; $s +e; a | b; c", True), (E, "{set,+e}; a | b; c", True), (E, "date +%F; a | b; c", False),
                                # a pipeline is judged in a flat list of commands only, so harmless groups and substitutions are refused above as well
                                (E, "if a | b; then c; fi", True), (E, "while a | b; do c; done", True), (E, "! a | b", True), (E, "c; ! a | b; d", True), (E, "trap 'true; exit' ERR; a | b", True), (E, "trap f ERR\na | b", True),
                                (E, "f() { a | b; c; }; cat <(f)", True), (E, "[[ x ]] && a | b", True), (E, "# note\na | b", True), (E, "echo '# x' | b; c", False), (E, 'n=$(grep -c "ok" f); a | b; echo "$n"', False),
                                (E, "grep 'ok$' f | b; c", False), (E, "echo $'it\\'s' | b; c", True), (E, 'echo "$(date) | x" | b; c', False), (E, "diff <(sort a) <(sort b) | c; d", False), (E, "a |\n b &&\n c", False),
                                (E, """v="${v#'"'}"; a | b && c; v="${v%'"'}\"""", True), (E, "a | b |\\\n| c", True), (E, "copr\\\noc a | b", True), (E, "!</dev/null a | b", True), (E, "coproc</dev/null a | b", True), (E, "x='$(a | b)'; echo \"${x@P}\"", True),
                                (["zsh", "-eo", "pipefail", "-c"], "x='$(a | b)'; echo ${(e)x}", True), (B, "shopt -s expand_aliases\nalias f='a | b; true'\nf", True),
                                (E, "$SHELL -c 'a | b'", True), (E, "shopt -s lastpipe; a | exec b", True), (["zsh", "-eo", "pipefail", "-c"], "a | exit 0", True), (E, 'x="${x:-y}"; a | b; c', False), (E, "a |\\\n b; c", False), (B, "coproc a | b", True), (B, "cat <<E\nit's\nE\na | b; echo 'x'", True), (B, "echo $((a | b); c)", True), (E, "cat <<E\nx=$(a | b)\nE", True), (E, "x=$(a | b)\ncat <<< y", True), (E, "a | b\ncat <<< y", False),
                                (B, "if c; then a | b; fi", True), (B, "{ a | b; }", True), (B, "a | b; echo fi", True), (E, "set +e; a | b; c", True), (E, "set +o errexit; a | b; c", True),
                                (["bash", "-c"], "set -euo pipefail; a | b; c", False), (["bash", "-c"], "set -o pipefail; a | b; c", True), (["bash", "-c"], "set -o errexit -o pipefail\na | b\nc", False),
                                (["bash", "-o", "errexit", "-o", "pipefail", "-c"], "a | b; c", False), (["bash", "-e", "+e", "-o", "pipefail", "-c"], "a | b; c", True)):
        check(f"record: {' '.join(shell)} {script!r}: a later command may hide the pipeline's failure: {want}", _m.masked_pipeline([*shell, script]) is want)
    (r / ".git/info/exclude").write_text("ev2/first.1.*\n"); (r / "ev2").mkdir(); (r / "ev2/first.1.log").write_text("x")
    rc, o = tool("record", "run", "--task", "first", "--out", str(r / "ev2"), "--cwd", str(r), "--", "true")
    check("record run: a number that the ignore rule does not cover is refused before anything is written", rc == 2 and "first.2" in o, (rc, o))
    check("record run: ... and nothing was written", sorted(x.name for x in (r / "ev2").iterdir()) == ["first.1.log"], list((r / "ev2").iterdir()))
    (r / "ev2/first.1.log").unlink(); (r / "ev2").rmdir(); (r / ".git/info/exclude").write_text("")
    for script, want in (("false | cat; echo done", 5), ("true | cat", 0), ("set -e; if false | cat; then echo x; fi", 5), ("set -e; trap 'true; exit' ERR; false | cat", 5)):
        rc, o = tool("record", "run", "--task", "later", "--out", str(Path(td) / "ev"), "--cwd", str(r), "--runs-no-tests", "--", *B, script); check(f"record run: {script!r} gives {want}", rc == want, (rc, o))
    (Path(td) / "other").mkdir()
    for a, b, want in (("target", "target", 0), ("target", "../whole/repo/target", 8), (f"{td}/shared", f"{td}/shared/", 8), ("../shared", f"{td}/shared", 0), (".", None, 0)):
        got = two({"cargo_target": a}, {"cargo_target": b, "worktree": str(Path(td) / "other")})
        check(f"ownership: cargo targets {a.replace(td, '<dir>')} and {str(b).replace(td, '<dir>')} of two worktrees give {want}", got == want, got)

    idn = ("--session", "s", "--scope", "s", "--owner", "o", "--evidence", "e", "--state", "s")
    r = Path(clean_path("out")); (r / ".git/info/exclude").write_text("ignored\n"); (r / "ignored").write_text("mine\n")
    for cmd in (("frame", "snapshot"), ("config", "snapshot", "--provider", "claude"), ("identity", "snapshot", *idn)):
        for where in ("a.txt", "new.json", ".git/index", ".git/new.json", "ignored"):
            before = (r / where).read_bytes() if (r / where).exists() else None
            rc, o = tool(*cmd, "--repo", str(r), "--out", str(r / where))
            check(f"{cmd[0]} snapshot does not write to {where} of the checkout", rc == 2 and before == ((r / where).read_bytes() if (r / where).exists() else None), (rc, o))
        out = Path(td) / f"{cmd[0]}.json"; got = [tool(*cmd, "--repo", str(r), "--out", str(out))[0] for _ in "12"]
        check(f"{cmd[0]} snapshot replaces its own earlier record", got == [0, 0], got)
    was = (Path(td) / "frame.json").read_bytes(); rc, o = tool("identity", "snapshot", *idn, "--repo", str(r), "--out", str(Path(td) / "frame.json"))
    check("a record of one kind does not replace one of another", rc == 2 and was == (Path(td) / "frame.json").read_bytes(), (rc, o))
    sh(r, "worktree", "add", "-q", str(Path(td) / "second")); rc, o = tool("frame", "snapshot", "--repo", str(Path(td) / "second"), "--out", str(r / ".git/x.json"))
    check("frame snapshot does not write among git's files of a linked worktree", rc == 2 and not (r / ".git/x.json").exists(), (rc, o))

print("--- absurdly long command lines ---")
long = {"pipes": ["bash", "-o", "pipefail", "-c", "x=$(" + "a |" * 33000 + ")"], "assignments": ["env", *(f"A{i}=a|b" for i in range(8500)), "bash"], "flock": ["flock"] * 16000 + ["a|b"],
        "env": ["env", "-u"] * 12000 + ["a|b"], "shells": ["bash", "s"] * 14000 + ["a|b"], "open": ["bash", "-o", "pipefail", "-c", "$(" * 190 + "a|b;" * 24000], "lines": ["bash", "-o", "pipefail", "-c", "a|b" + "\n" * 100000],
        "semicolons": ["bash", "-eo", "pipefail", "-c", "a|b" + ";" * 100000], "sets": ["bash", "-eo", "pipefail", "-c", "a|b;" + "set " * 25000], "traps": ["bash", "-eo", "pipefail", "-c", "a|b;" + "trap " * 20000]}
for name, c in long.items():
    t0 = time.process_time(); _m.masked_pipeline(c); took = time.process_time() - t0; check(f"record: 100 kB of {name} are judged in a moment", took < 3, took)

print()
print(f"{'FAILED: ' + str(len(FAIL)) if FAIL else 'all checks passed'}")
sys.exit(1 if FAIL else 0)
