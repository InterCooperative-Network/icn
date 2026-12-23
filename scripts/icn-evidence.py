#!/usr/bin/env python3
"""icn-evidence.py - session frames, verification records and CI classification.

Small, deterministic, offline commands that replace prose procedures agents get wrong. `--help` lists all of them:

  frame snapshot|check   Record where work stands (host, worktree, HEAD, dirty-state fingerprint,
                         active builds, stated authorization) and later say whether that record is
                         still true. A checkpoint is a claim about a moment; this finds out whether
                         the moment has passed. It never treats authorization as verifiable.

  record run|check       Run ONE command with its exit status preserved, bind the result to the exact
                         source tree, and refuse to call it verification when the run was vacuous
                         (no tests ran) or the tree changed underneath it. `record check` says whether
                         a stored record still describes the tree you have now AND states what it did
                         and did not prove, as an assurance level:
                           1 structurally valid        the file has the fields of a record
                           2 internally consistent     recomputed from its own hash-bound log and fields;
                                                       catches a hand-edit that left the parts disagreeing.
                                                       A forger who recomputes every field defeats level 2.
                           3 integrity verified        the record's sha256 equals a digest retained
                                                       INDEPENDENTLY of it (--expect-digest, or the entry in a
                                                       seal manifest, --sealed-by). Only as independent as
                                                       where you kept that digest.
                           4 authenticated provenance  UNAVAILABLE: this tool has no signing or key infrastructure.
                           5 independently reproduced  never claimed by `record check`: only a second `record run`
                                                       by someone else, compared by a person, shows it.
                         A checksum stored inside the record (self_digest) is accident detection, not proof of
                         authenticity. `--require-assurance N` makes a lower level rc 6.

  ci-classify            Classify `gh pr checks --json name,bucket,state,workflow` output against a
                         REQUIRED set resolved for the PR's actual base. A skipped or cancelled check
                         is not a pass; an unresolved required set is "unknown", not "green"; a result
                         for another head is stale. This is a status report, NOT a merge verdict:
                         readiness belongs to `icn-merge-pr`.

  scope                  List working-tree changes outside an allowed path set (scope drift), with a
                         recovery note that PRESERVES the change first. Never reverts anything.

  ownership              Given delegated tasks with paths, worktrees and Cargo target dirs, report
                         overlapping writers before they collide.

  review bind|check      Bind a review to the exact head it examined. A later `check` says the review
                         is STALE when the head moved; it also refuses to count a reviewer who is the
                         author, and never counts a second reviewer's agreement as verification.

  session-state          Classify a session's standing from host-qualified observations. A failed
                         registration never means "no session"; unknown stays unknown.

  lifecycle              From evidence flags, report the highest delivery state actually supported
                         (implemented ... independently reproducible) and every claim that is not.

  seal create|verify     Write / check a manifest of every file in an evidence directory. The manifest
                         excludes itself by exact relative PATH only (a nested file with the same name is
                         still sealed), records the file count, and `verify` fails on any missing, extra,
                         changed or symlinked entry. An unsealed directory is not evidence.
                         Empty directories are not recorded; a pipe, socket or device is refused.

No network. No mutation of the repository.
Frames, identity records and seals name the host, user and absolute local paths: keep them out of public places.
Caution: `record run` stores the command line and its full output in the evidence directory. Never put
a secret on a recorded command line or in its output; the tool redacts only the remote URL it records. Exit codes are meaningful and distinct per command.
"""

from __future__ import annotations

import argparse
import datetime as dt
import hashlib
import ipaddress
import json
import math
import os
import posixpath
import re
import shlex
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
from pathlib import Path

SCHEMA_FRAME = "icn-session-frame/1"
SCHEMA_RECORD = "icn-verification-record/2"
SCHEMAS_RECORD = ("icn-verification-record/1", SCHEMA_RECORD)   # /1 has no self_digest or expect_markers
EXIT_OK, EXIT_ERROR, EXIT_STALE, EXIT_WRONG_HOST, EXIT_REJECTED, EXIT_UNKNOWN = 0, 2, 3, 4, 5, 6
EXIT_OUT_OF_SCOPE, EXIT_OWNERSHIP = 7, 8
EXIT_UNSUPPORTED = 9
EXIT_SEAL = 10
CLOCK_SKEW_S = 60                # how far ahead another clock may be before a timestamp is not believed
MAX_HASH_BYTES = 5 * 1024 * 1024


def now() -> str:
    return dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


# Repository settings that let git pass over an edit: a file watcher's word that nothing changed, and not looking at a file's change time.
GIT = ["git", "-c", "core.fsmonitor=false", "-c", "core.trustctime=true", "-c", "core.checkStat=default"]


def git_env() -> dict:
    """Without the variables that point git at a repository other than the directory it runs in (set inside git hooks).
    GIT_OPTIONAL_LOCKS=0: `git status` does not write to an index, a submodule's included."""
    drop = ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_PREFIX", "GIT_NAMESPACE")
    return {**{k: v for k, v in os.environ.items() if k not in drop}, "LC_ALL": "C", "GIT_OPTIONAL_LOCKS": "0"}


def raw(name) -> bytes:
    """A file name as the bytes it has on disk, which need not be UTF-8."""
    return os.fsencode(str(name))


def shown(name: str) -> str:
    return name if name.isprintable() else repr(name)


def run_git(cwd: Path, *args: str) -> subprocess.CompletedProcess:
    """`git diff` stores the file times it has looked up in the index, whatever GIT_OPTIONAL_LOCKS says, and this tool changes nothing in
    a repository. So `diff` and `status` get a copy of the index. The copy keeps the original's time: git compares that time
    with a file's to know which files it has to read again, and with a newer one it would pass over an edit."""
    env = git_env()
    if args[0] not in ("diff", "status"):
        return subprocess.run([*GIT, *args], cwd=cwd, capture_output=True, env=env)
    index = subprocess.run([*GIT, "rev-parse", "--git-path", "index"], cwd=cwd, capture_output=True, env=env).stdout.removesuffix(b"\n")
    with tempfile.TemporaryDirectory(prefix="icn-evidence-") as td:
        try:
            shutil.copy2(os.path.join(raw(cwd), index), os.path.join(raw(td), b"index"))
            env["GIT_INDEX_FILE"] = os.path.join(td, "index")
        except FileNotFoundError:
            pass                    # nothing was ever staged here
        # a split index would leave a new part of itself beside the original, and a changed index calls the repository's own hook
        return subprocess.run([*GIT, "-c", "core.splitIndex=false", "-c", "core.hooksPath=/dev/null", *args], cwd=cwd, capture_output=True, env=env)


def git(cwd: Path, *args: str, check: bool = True, unlisted: list | None = None) -> str:
    """git passes over a directory it cannot list with a warning and exit 0. That is an error here, unless the caller
    takes the warnings in `unlisted` and reports them itself."""
    p = run_git(cwd, *args)
    said = os.fsdecode(p.stderr)
    if check and p.returncode != 0:
        raise SystemExit(f"git {' '.join(args)} failed in {cwd}: {said.strip()[:200]}")
    missed = [ln for ln in said.splitlines() if "could not open directory" in ln]
    if unlisted is not None:
        unlisted += missed
    elif missed:
        raise SystemExit(f"unreadable directory in {cwd}, so its content is unknown: {missed[0][:200]}")
    return os.fsdecode(p.stdout)


_KINDS = {"text": (lambda v: isinstance(v, str) and v.strip() != "", "a non-empty text"), "str": (lambda v: isinstance(v, str), "a text"),
          "object": (lambda v: isinstance(v, dict), "an object"), "list": (lambda v: isinstance(v, list), "a list"),
          "texts": (lambda v: isinstance(v, list) and all(isinstance(x, str) and x.strip() for x in v), "a list of non-empty texts"),
          "strs": (lambda v: isinstance(v, list) and all(isinstance(x, str) for x in v), "a list of texts")}


def misshapen(doc, what: str, **fields: str) -> list[str]:
    """What is wrong with the shape of `doc`, an input this tool did not just make itself. `fields` gives a kind for each field a
    verdict rests on; with a `?` it may be absent or null. A wrong shape is an error, never an empty answer."""
    if not isinstance(doc, dict):
        return [f"{what} is not an object"]
    return [f"{what}: `{k}` must be {_KINDS[kind.rstrip('?')][1]}" for k, kind in fields.items()
            if not (kind.endswith("?") and doc.get(k) is None) and not _KINDS[kind.rstrip("?")][0](doc.get(k))]


def walk(base: Path) -> list[Path]:
    """Everything below `base`, sorted; linked directories are listed, not entered. Unlike rglob, a directory that cannot
    be listed raises OSError instead of looking empty."""
    def fail(exc: OSError):
        raise exc
    return sorted(Path(d) / n for d, dirs, files in os.walk(base, onerror=fail) for n in dirs + files)


def is_kind(f: Path, test) -> bool:
    """stat.S_ISREG / S_ISDIR of what `f` leads to. Absent is False; not being allowed to look raises PermissionError."""
    try:
        return test(os.stat(f).st_mode)
    except PermissionError:
        raise
    except (OSError, ValueError):
        return False


def recorded_worktree(value) -> Path | None:
    """A worktree recorded in an evidence file must be an absolute path. An empty or relative spelling would be
    read as whatever checkout the CALLER stands in, so it is rejected (None), never defaulted."""
    if isinstance(value, str) and value.startswith("/") and "\0" not in value:
        return Path(value)
    return None


def toplevel(cwd: Path) -> Path:
    return Path(git(cwd, "rev-parse", "--show-toplevel").removesuffix("\n"))      # a directory's name may end in a space


GONE = "gone"


def hidden_edits(root: Path) -> list[tuple[str, str]]:
    """(path, what is there now) for each tracked file that differs from the index although git is told to pass over it
    (`update-index --assume-unchanged` or `--skip-worktree`). What is there: content id, executable bit and link or not, or GONE.
    A sparse checkout leaves files out on purpose: those its rules exclude are not reported."""
    modes = git(root, "config", "--bool", "core.fileMode", check=False).strip() != "false"
    sparse = git(root, "config", "--bool", "core.sparseCheckout", check=False).strip() == "true"
    out, left_out = [], []
    for e in git(root, "ls-files", "-v", "-s", "-z").split("\0"):
        tag, _, rest = e.partition(" ")
        if not (tag == "S" or tag.islower()):
            continue
        meta, _, rel = rest.partition("\t")
        mode, was_id = meta.split()[:2]
        f = root / rel
        if mode == "160000" and is_kind(f, stat.S_ISDIR):      # a submodule: its commit. A directory without .git is one not checked out
            now_is = git(f, "rev-parse", "HEAD").strip() if os.path.lexists(f / ".git") else was_id
            if now_is != was_id:
                out.append((rel, now_is))
        elif mode != "160000" and (f.is_symlink() or is_kind(f, stat.S_ISREG)):
            link = f.is_symlink()
            p = subprocess.run(["git", "hash-object", "--stdin"] if link else ["git", "hash-object", "--", rel], cwd=root,
                               input=raw(os.readlink(f)) if link else b"", capture_output=True, env=git_env())
            if p.returncode != 0:
                raise SystemExit(f"unreadable file in {root}, so its content is unknown: {rel}")
            now_id, runs = p.stdout.decode().strip(), not link and bool(os.lstat(f).st_mode & 0o100)
            if now_id != was_id or (modes and runs != (mode == "100755")) or link != (mode == "120000"):
                out.append((rel, f"{now_id} {'x' if runs else '-'}{'l' if link else '-'}"))
        elif sparse and tag in "Ss":
            left_out.append(rel)
        else:
            out.append((rel, GONE))     # deleted, or something of another kind stands in its place
    if left_out:                        # of these, the ones the sparse rules do include were deleted (needs git 2.41 or later)
        p = subprocess.run(["git", "sparse-checkout", "check-rules", "-z"], cwd=root, input=raw("\0".join(left_out)) + b"\0", capture_output=True, env=git_env())
        out += [(n, GONE) for n in os.fsdecode(p.stdout).split("\0") if n] if p.returncode == 0 else []
    return sorted(out)


def fingerprint(root: Path) -> dict:
    """A hash of HEAD, tracked edits and the full content and executable bit of untracked, non-ignored files. A file whose
    staged content is neither HEAD's nor the working tree's counts with both.
    Known blind spots (by design, stated): git-ignored files, the inside of nested repositories/submodules, edits
    that git itself undoes when it stores the file (line endings, filters), and an edit of the same length whose file time is
    put back within the second in which git last looked at the file. 'clean' when there is nothing beyond HEAD."""
    head = git(root, "rev-parse", "HEAD").strip()
    # Without these options the repository's own configuration can make an edit look like nothing.
    plain = ("--no-ext-diff", "--no-textconv", "--ignore-submodules=none")
    staged, unstaged = (set(git(root, "diff", *plain, "--no-renames", "--name-only", "-z", *w).split("\0")) - {""} for w in (("--cached", "HEAD"), ()))
    dp = run_git(root, "diff", *plain, "--binary", "HEAD")
    if dp.returncode != 0:
        raise SystemExit(f"git diff failed in {root}: refusing to fingerprint a tree it cannot read")
    diff = dp.stdout
    if both := staged & unstaged:
        diff += "".join(f"staged {e}\n" for e in git(root, "ls-files", "-s", "-z").split("\0") if e.partition("\t")[2] in both).encode("utf-8", "surrogateescape")
    diff += b"".join(raw(f"hidden {n} {oid}\n") for n, oid in hidden_edits(root))
    untracked = [u for u in git(root, "ls-files", "--others", "--exclude-standard", "-z").split("\0") if u]
    h = hashlib.sha256()
    h.update(diff)
    for rel in sorted(untracked):
        f = root / rel
        h.update(raw(rel) + b"\0")
        try:
            if f.is_symlink():
                h.update(b"symlink:" + raw(os.readlink(f)))
            else:
                sh = hashlib.sha256()
                with open(f, "rb") as fh:
                    for chunk in iter(lambda: fh.read(1 << 20), b""):
                        sh.update(chunk)
                h.update(sh.digest())
                if f.stat().st_mode & 0o111:
                    h.update(b"\0x")      # no path starts with NUL, so this cannot be read as the next file's name
        except PermissionError as exc:
            raise SystemExit(f"unreadable file in {root}, so its content is unknown: {rel}") from exc
        except OSError as exc:
            h.update(f"unreadable:{exc.errno}".encode())
    dirty = bool(diff) or bool(untracked)
    return {"head": head, "dirty": dirty, "tracked_diff_bytes": len(diff),
            "untracked_files": len(untracked),
            "tree_sha256": h.hexdigest() if dirty else "clean"}


def active_builds(root: Path | None = None) -> list[dict]:
    out = []
    for pid_dir in Path("/proc").iterdir():
        if not pid_dir.name.isdigit() or int(pid_dir.name) == os.getpid():
            continue
        try:
            argv = (pid_dir / "cmdline").read_bytes().split(b"\0")
            exe = Path(argv[0].decode(errors="replace")).name if argv and argv[0] else ""
            if exe not in ("cargo", "rustc", "icn-cargo-serial", "clippy-driver", "rustdoc"):
                continue
            cwd = os.readlink(pid_dir / "cwd")
        except (OSError, IndexError):
            continue
        if root is None or cwd == str(root) or cwd.startswith(str(root) + "/"):
            out.append({"pid": int(pid_dir.name), "exe": exe, "cwd": cwd})
    return sorted(out, key=lambda d: d["pid"])


def inside_tree(root: Path, out: str | None) -> str | None:
    """Why a file must not be written at `out`: inside the checkout and not ignored, it is itself a change to the tree it describes."""
    if not out:
        return None
    p, top = Path(os.path.realpath(out)), Path(os.path.realpath(root))
    own = run_git(top, "rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir").stdout.splitlines()
    if any(p.is_relative_to(d) for d in [top / ".git", *(os.path.realpath(os.fsdecode(d)) for d in own)]):
        return f"{out} is among git's own files. Give a place outside the checkout"
    if not p.is_relative_to(top) or run_git(top, "check-ignore", "-q", "--", str(p)).returncode == 0:
        return None
    return f"{out} is inside the checkout and not ignored by git: writing it changes the tree it would describe. Give a place outside the checkout"


def emit(obj: dict, path: str | None) -> None:
    """Write a record. An existing file is replaced only when it is empty or itself a record of the same kind."""
    text = json.dumps(obj, indent=2, sort_keys=True) + "\n"
    if path:
        if os.path.isfile(path) and os.path.getsize(path):
            try:
                old = json.loads(Path(path).read_bytes())
            except (ValueError, RecursionError):
                old = None
            if not (isinstance(old, dict) and str(old.get("schema")).split("/")[0] == obj["schema"].split("/")[0]):
                raise SystemExit(f"{path} exists and is no {obj['schema'].split('/')[0]} record, so it is not overwritten")
        Path(path).write_text(text)
    else:
        sys.stdout.write(text)


# ----------------------------------------------------------------------------- frame

def cmd_frame_snapshot(a: argparse.Namespace) -> int:
    root = toplevel(Path(a.repo or "."))
    if why := inside_tree(root, a.out):
        raise SystemExit(f"frame snapshot: {why}")
    branch = git(root, "branch", "--show-current").strip() or "(detached)"
    guard = git(root, "config", "--get", f"branch.{branch}.pushRemote", check=False).strip()
    auth = a.authorization or (Path(a.authorization_file).read_text() if a.authorization_file else "")
    fp = fingerprint(root)
    frame = {
        "schema": SCHEMA_FRAME, "created_at": now(),
        "host": socket.gethostname(), "user": os.environ.get("USER", ""),
        "campaign": a.campaign or "", "objective": a.objective or "",
        "repo_root": str(root), "worktree": str(root), "branch": branch,
        "head": fp["head"], "head_subject": git(root, "log", "-1", "--format=%s").strip(),
        "tree": fp,
        "publication": {"push_guard": redact_url(guard) or None,
                        "local_only": bool(guard) and guard.upper().startswith("DO-NOT-PUSH")},
        "active_builds": active_builds(root),
        "authorization": {"text": auth.strip(), "sha256": hashlib.sha256(auth.strip().encode()).hexdigest(),
                          "machine_verifiable": False},
        "next_action": a.next_action or "",
        "do_not_assume": [
            "that the authorization above is still in force: restate it before any publish or merge",
            "that this frame describes the tree now: run `frame check` first",
        ],
    }
    emit(frame, a.out)
    return EXIT_OK


def cmd_frame_check(a: argparse.Namespace) -> int:
    try:
        f = json.loads(Path(a.file).read_text())
        bad = misshapen(f, "frame", schema="text", host="text", branch="text", head="text", created_at="text", tree="object", active_builds="list?")
        bad = bad or misshapen(f["tree"], "tree", tree_sha256="text")
        bad += ["`active_builds` holds something other than builds"] if not bad and not all(isinstance(b, dict) and isinstance(b.get("pid"), int) for b in f.get("active_builds") or []) else []
        if bad or f["schema"] != SCHEMA_FRAME:
            raise ValueError("; ".join(bad) or "not a session frame")
        created = dt.datetime.strptime(f["created_at"], "%Y-%m-%dT%H:%M:%SZ").replace(tzinfo=dt.timezone.utc)
    except (OSError, ValueError) as exc:
        print(f"UNKNOWN: cannot read a session frame from {a.file}: {exc}", file=sys.stderr)
        return EXIT_ERROR
    reasons: list[str] = []
    if f["host"] != socket.gethostname():
        print(f"WRONG_HOST: frame was written on {f['host']}, this is {socket.gethostname()}; "
              "worktree state cannot be verified from here (treat as observed-through-evidence)")
        print("authorization: not machine-verifiable; restate before any publish or merge")
        return EXIT_WRONG_HOST
    root = recorded_worktree(f.get("worktree"))
    if root is None:
        print("UNKNOWN: the frame's worktree is not an absolute path (an empty or relative path would be read as the caller's checkout)", file=sys.stderr)
        return EXIT_ERROR
    if not (root / ".git").exists():
        print(f"STALE: worktree {root} no longer exists on this host")
        return EXIT_STALE
    cur = fingerprint(root)
    branch = git(root, "branch", "--show-current").strip() or "(detached)"
    if branch != f["branch"]:
        reasons.append(f"branch {f['branch']} -> {branch}")
    if cur["head"] != f["head"]:
        reasons.append(f"HEAD {f['head'][:9]} -> {cur['head'][:9]}")
    if cur["tree_sha256"] != f["tree"]["tree_sha256"]:
        reasons.append("working tree differs from the recorded state "
                       f"({f['tree']['tree_sha256'][:9]} -> {cur['tree_sha256'][:9]})")
    age = (dt.datetime.now(dt.timezone.utc) - created).total_seconds()
    if age < -CLOCK_SKEW_S:
        reasons.append("the frame is dated in the future, so its age is unknown")
    if age > a.max_age:
        reasons.append(f"frame is {int(age)}s old (limit {a.max_age}s)")
    builds = active_builds(root)
    recorded = {b["pid"] for b in (f.get("active_builds") or [])}
    new_builds = [b for b in builds if b["pid"] not in recorded]
    gone = [b for b in (f.get("active_builds") or []) if b["pid"] not in {x["pid"] for x in builds}]
    if new_builds:
        reasons.append(f"build running in this worktree that the frame did not know: pids {[b['pid'] for b in new_builds]}")
    if gone:
        print(f"note: recorded builds no longer running: pids {[b['pid'] for b in gone]} (did they finish or die? check their logs)")
    print("authorization: not machine-verifiable; restate before any publish or merge")
    if reasons:
        print("STALE: " + "; ".join(reasons))
        return EXIT_STALE
    print("VALID: branch, HEAD and working tree match the frame")
    return EXIT_OK


# ----------------------------------------------------------------------------- record

RESULT = re.compile(r"test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                    r"(\d+) measured; (\d+) filtered out")
RUNNING = re.compile(r"^running (\d+) tests?$", re.M)


# The final line of a pytest run ("== 2 passed, 1 skipped in 0.03s ==", "no tests ran in 0.01s") and of a nextest run
# ("Summary [   0.5s] 3 tests run: 2 passed, 1 failed, 4 skipped").
PYTEST = re.compile(r"^(?:=+ )?((?:\d+ (?:subtests )?[a-z]+(?:, )?)+|no tests ran) in \d[\d.]*s\b", re.M)
NEXTEST = re.compile(r"^\s*Summary \[[^\]]*\]\s+[\d/]+ tests? run: (.*)$", re.M)
# "xfailed" is not counted as passed: pytest prints the same word for `xfail(run=False)`, whose body never ran.
WORDS = {"passed": "passed", "xfailed": "ignored", "xpassed": "passed", "failed": "failed", "error": "failed",
         "errors": "failed", "timed": "failed", "exec failed": "failed", "subtests passed": "passed", "subtests failed": "failed",
         "skipped": "ignored", "deselected": "filtered_out", "warning": None, "warnings": None}       # None: known, but no test


# unittest: "Ran 3 tests in 0.001s", then "OK", "FAILED (failures=1, skipped=1)" or "NO TESTS RAN". "Ran" includes the skipped.
UNITTEST = re.compile(r"^Ran (\d+) tests? in [^\n]*\n\s*^(OK|FAILED|NO TESTS RAN)(?: \(([^)]*)\))?", re.M)


COLOUR = re.compile(r"\x1b\[[0-?]*[ -/]*[@-~]")


def count(digits: str) -> int:
    """A number from a log. Python refuses to read or write thousands of digits; such a number only has to stay a large one."""
    return int(digits) if len(digits) <= 600 else 10 ** 600


def parse_tests(log: str) -> dict:
    """Counts from every libtest, nextest, pytest and unittest summary in the log. `ran` is what libtest DISCOVERED (ignored
    tests included), so whether anything was executed is judged from passed + failed, never from `ran`."""
    log = COLOUR.sub("", log)
    res = [m.groups() for m in RESULT.finditer(log)]
    out = {
        "suites": len(res),
        "passed": sum(count(r[1]) for r in res), "failed": sum(count(r[2]) for r in res),
        "ignored": sum(count(r[3]) for r in res), "filtered_out": sum(count(r[5]) for r in res),
        "ran": sum(count(n) for n in RUNNING.findall(log)),
        "any_suite_failed": any(r[0] == "FAILED" for r in res),
    }
    for m in [*PYTEST.finditer(log), *NEXTEST.finditer(log)]:
        words = re.findall(r"(\d+) ((?:subtests |exec )?[a-z]+)", m.group(1))
        said = [(count(n), WORDS.get(w)) for n, w in words]
        if not any(w in WORDS for _, w in words) and m.group(1) != "no tests ran":
            continue                # some other program's "12 files in 0.5s"
        out["suites"] += 1
        for n, k in said:
            if k:
                out[k] += n
                out["ran"] += n if k in ("passed", "failed") else 0
                out["any_suite_failed"] |= k == "failed" and n > 0
    for m in UNITTEST.finditer(log):
        n = {k: count(v) for k, v in re.findall(r"([a-z ]+)=(\d+)", (m.group(3) or "").replace(", ", ","))}
        bad = n.get("failures", 0) + n.get("errors", 0) + n.get("unexpected successes", 0)
        idle = n.get("skipped", 0) + n.get("expected failures", 0)       # as for pytest's xfailed
        good = max(0, count(m.group(1)) - bad - idle)
        out["suites"] += 1
        out["passed"] += good; out["failed"] += bad; out["ignored"] += idle; out["ran"] += good + bad
        out["any_suite_failed"] |= m.group(2) == "FAILED"
    return out


# What may stand between a shell's name and its script for pipefail to be believed. Everything else counts as not understood.
_OPT_NAMES = r"(?:allexport|errexit|errtrace|functrace|noclobber|noglob|nounset|verbose|xtrace|pipefail)"
SHELL_ARGS = re.compile(rf"(?:--(?:norc|noprofile|login|posix)\0|[-+]O\0[a-z_]+\0|[-+][abCcEefhilmTuvx]*(?:o[abCcEefhilmTuvx]*\0{_OPT_NAMES})?\0)*(?:--?\0)?")
LEADING_SETS = re.compile(rf"\s*(?:set(?:[ \t]+-[abCEefhmTuvx]*(?:o[ \t]+{_OPT_NAMES})?(?=[\s;&]))+[ \t]*(?:;|&&|\n)\s*)+")
_SHELL = r"r?(?:ba|z|da|k|mk|a|c|tc|fi|)sh(?:-static|[-.\d]*)"
SHELL = re.compile(_SHELL + r"(?::[\w.-]+)?")                                 # `bash:5` is a container image
DASH_C = re.compile(r"-[a-zA-Z]*c[a-zA-Z]*|--c(?:all|ommand)?(?:=.*)?", re.S)
JOINS_WORDS = ("ssh", "watch", "parallel")                                 # these run their arguments, joined, through another shell
TAKES_SCRIPT = JOINS_WORDS + ("script", "su", "runuser", "sg", "flock")
# within a longer text: `bash ... -c`, `bash <<`, and a program that takes a script, with a pipe inside one of its quoted arguments
_ONE_PIPE = r"(?<!\|)\|(?!\|)"
SHELL_INSIDE = re.compile(rf"(?<![\w.-]){_SHELL}(?:(?=\s)(?:\\\n|[^\n;&|]){{0,300}}?\s['\"]?-[a-zA-Z]{{0,30}}c[a-zA-Z]{{0,30}}(?!\w)|\s*<<)"
                          rf"|(?<![\w.-])(?:{'|'.join(TAKES_SCRIPT)})(?=\s)(?:[^\n;&|'\"\\]|\\.|\\\n|'[^']*'|\"(?:[^\"\\]|\\.|\\\n)*\"){{0,300}}?"
                          rf"(?:'[^'|]*(?:\|\|[^'|]*)*{_ONE_PIPE}|\"(?:[^\"\\|]|\\.|\\\n|\|\|)*{_ONE_PIPE})")
UNDOES_PIPEFAIL = re.compile(r"pipefail|setopt|\bcoproc\b|\bemulate\b|\beval\b|(?<!\S)\+[a-z]*o\b|\bshopt\s+(?:-\w+\s+)*-\w*u")


def has_pipe(text: str) -> bool:
    return "|" in text.replace("||", "")


def drops_status(script: str) -> bool:
    """Is there a pipeline whose status the shell drops even with pipefail: `<(a | b)`, `echo $(a | b)`, `export x=$(a | b)`,
    `x=$(a | b) command`? Only a plain assignment, `x=$(a | b)`, keeps it. Bash does not pass `set -e` on into `$(...)`, so there a
    command after the pipeline hides it too."""
    if not has_pipe(script):
        return False
    found = list(re.finditer(r"[<>]\(|\$\(", script))
    if "`" in script or len(found) > 200 or found and re.search(r"(?<![\w-])case(?![\w-])|(?<!<)<<(?!<)", script):       # `a)` in a case closes nothing; a here-document is no command
        return True
    outer, closed, is_open = 0, {}, []
    for m in re.finditer(r"[()]", script):
        if m.group() == "(":
            is_open.append(m.end())
        elif is_open:
            closed[is_open.pop()] = m.end()
    for m in found:
        end = closed.get(m.end(), len(script))
        if script[m.end():m.end() + 1] == "(" and closed.get(m.end() + 1) == end - 1:
            continue            # `$((1|2))` is arithmetic; `$((a | b); c)` is not
        body = script[m.end():end - 1]
        if not has_pipe(body):
            continue
        behind = re.search(r"(?<!\|)\|(?!\|)[^;\n]*(?:[;\n]|\Z)", body)        # the first pipeline; after it comes the most text
        if m.start() < outer or behind and body[behind.end():].strip():
            return True
        outer = end
        before = script[:m.start()]
        assigns = (m.group(0) == "$(" and re.search(r"(?:^|[\n;&|({]|\b(?:then|do|else)\s)\s*\w+\+?=\"?\Z", before[-200:])
                   and len(re.findall(r'(?<!\\)"', before.removesuffix('"'))) % 2 == 0)       # not within a quoted text
        if not assigns or not re.match(r'"?[ \t]*(?:\Z|[\n;&|)])', script[end:]):
            return True
    return False


_COMPOUND = re.compile(r"[(){}]|(?<![^\s;&|])(?:if|then|else|elif|fi|for|while|until|do|done|case|esac|select|function)(?![^\s;&|<>])")
_ALONE = re.compile(r"(?<![&<>|])&(?![&>])")                               # `&` that sends a command to the background


def later_command_hides(script: str, errexit: bool) -> bool:
    """May what stands after a pipeline replace its status? Without `set -e` any later command may. With it, bash stops at a failed
    pipeline, except left of `&&` and `||`, in the background, and within a group or function that stands there. A flat script is judged
    statement by statement, any other as a whole, and what is harmless there is refused too (`a | b || exit 1`)."""
    text = re.sub(r"\\\n", " ", script)
    plain = not re.search(r"#|\$['(]|<<", text)        # else a quote may be part of a comment or a text, or hold a pipeline
    if plain:
        text = re.sub(r"\\.|'[^']*'|\"(?:[^\"\\]|\\.)*\"|\$\{\w+\}", "q", text, flags=re.S)
    text = re.sub(r"\|(?<!\|\|)[ \t]*\n[ \t\n]*", "| ", text.replace("|&", "|"))
    if errexit and plain and not _COMPOUND.search(text):
        parts = [x for x in re.split(r"[;\n]", text) if x.strip()]
        for n, part in enumerate(parts):
            pipe = re.search(_ONE_PIPE, part)
            if pipe and ("||" in part[pipe.end():] or _ALONE.search(part, pipe.end()) or "&&" in part[pipe.end():] and n < len(parts) - 1):
                return True
        return False
    pipe = re.search(_ONE_PIPE, text)
    if not pipe:
        return False
    rest = text[pipe.end():]
    if "||" in rest or _ALONE.search(rest):
        return True
    if errexit:
        return "&&" in rest or "$(" in rest and bool(re.search(r"\(\s*\)|\bfunction\b", text))        # `$(f)` runs f without `set -e`
    return any(set(x.replace(")", " ").split()) - {"}", "fi"} for x in re.split(r"[;\n]", rest)[1:])


def _dash_c(w: str) -> bool:
    return bool(DASH_C.fullmatch(w) or has_pipe(w) and re.match(r"-[a-zA-Z]*c", w))      # also `-c'a | b'` as one word


ENV_PLAIN = re.compile(r"-[i0v]*|-[i0v]*[uCa].+|--(?:ignore-environment|null|debug|list-signal-handling)|--(?:unset|chdir|argv0|(?:default|ignore|block)-signal)=.*|\w+=.*", re.S)


def _env_splits(words: list[str]) -> bool:
    """Might env's own options hold `-S`, which makes a command line out of one word? An option that is not known counts as one."""
    value = False
    for w in words:
        if value:
            value = False
        elif re.fullmatch(r"-[i0v]*[uCa]|--unset|--chdir|--argv0", w):
            value = True
        elif not ENV_PLAIN.fullmatch(w):
            return w.startswith("-")
    return False


def masked_pipeline(cmd: list[str]) -> bool:
    """Might a pipeline in this command hide a failure? A shell is cleared only when it is understood completely: plain options that leave
    pipefail on (or a script that begins by setting it), and nothing later that could turn it off or start another shell. Not looked into:
    a failing command that is not a pipeline and that a later command hides (`false; echo done`), a pipeline that is negated or a condition (also within a function called there),
    what a script file, a sourced file or text piped into a shell does, and a pipeline that a program not named above hands to a shell itself."""
    last = max((i for i, w in enumerate(cmd) if has_pipe(w)), default=None)
    if last is None:
        return False
    names = ["" if re.match(r"\w+=", w) else Path(w).name for w in cmd]     # `SHELL=/bin/bash` names no program
    if sum(1 for n, w in zip(names, cmd) if n in ("env", "flock") or SHELL.fullmatch(n) or not n and has_pipe(w)) > 50:
        return True         # nobody writes this, and each is compared with all that follows
    shells = [i for i, n in enumerate(names[:last]) if SHELL.fullmatch(n)]
    before = set(names[:last])
    if before & {*TAKES_SCRIPT} - {"flock"} or any(SHELL_INSIDE.search(w) for w in cmd):
        return True
    if any(_env_splits(cmd[i + 1:]) for i, n in enumerate(names[:last]) if n == "env") or {"npx", "npm"} & before and any(_dash_c(w) for w in cmd):
        return True
    for i, w in enumerate(cmd):         # a pipeline that comes in as a variable, named again after a program that could run it
        if has_pipe(w) and (m := re.match(r"(\w+)=", w)) and any(SHELL.fullmatch(n) or n in TAKES_SCRIPT for n in names[i + 1:]):
            if any(re.search(rf"\b{m.group(1)}\b", re.sub(r"[\\'\"]", "", x)) for x in cmd[i + 1:]):
                return True
    if any((m := re.match(r"--[\w-]+=(.+)", w, re.S)) and SHELL.fullmatch(Path(m.group(1)).name) for w in cmd):
        return True         # `--entrypoint=bash`: what follows is for that shell, in an order only the program knows
    for i in [k for k, n in enumerate(names[:last]) if n == "flock"]:
        if any(_dash_c(w) for w in cmd[i + 1:min([k for k in shells if k > i], default=len(cmd))]):
            return True
    for i, following in zip(shells, [*shells[1:], len(cmd)]):
        verdict = _shell_masks(names[i], cmd[i + 1:])
        if verdict is not None:
            return verdict
        # what looks like a script file may be a container's or a user's name (`--entrypoint bash alpine -c ...`)
        if any(_dash_c(w) for w in cmd[i + 1:following]):
            return True
    return False


def _shell_masks(name: str, words: list[str]) -> bool | None:
    """The answer for one shell and the words after it; None when it runs a script file, which says nothing."""
    text = "\0".join(words) + "\0"
    m = SHELL_ARGS.match(text)
    script, *args = text[m.end():-1].split("\0")
    options = m.group(0).split("\0")
    if not any(re.fullmatch(r"-[a-zA-Z]*c[a-zA-Z]*", o) for o in options):
        return None if script and script[0] not in "-+" and not has_pipe(script) else True
    if script[:1] in ("-", "+"):        # an option that is not understood, not the script
        return True
    on = errexit = False
    for o, value in zip(options, [*options[1:], ""]):
        if value == "pipefail":
            on = o[0] == "-"
        if value == "errexit" or re.match(r"[-+][a-zA-Z]*e", o):
            errexit = o[0] == "-"
    first = lead.group(0) if (lead := LEADING_SETS.match(script)) else ""
    on |= bool(re.search(r"o[ \t]+pipefail\b", first))
    if not on or re.match(r"fi|t?c", name):         # fish and csh have no pipefail
        return True
    rest = re.sub(r"\\\n|[_\\'\"]", "", script[len(first):].lower())
    errexit |= bool(re.search(r"(?<!\S)-[a-zA-Z]*e|\berrexit\b", first))
    errexit &= not re.search(r"\bset\s[^\n;&|]{0,300}?[+${`]|(?<![^\s,{])\+[a-z]*(?:e|o\s+errexit)", rest)       # `set +e`, `set $x`, `$s +e`
    given = any(has_pipe(w) for w in args) and any(Path(w).name in TAKES_SCRIPT for w in [*args, *re.split(r"[\s;&|()]+", script)])
    given |= bool(re.search(r"\btrap\b", rest) and re.search(r"\bexit\s+[\d$]", rest))         # the trap, or a function it calls, may set the status
    return given or bool(UNDOES_PIPEFAIL.search(rest) or drops_status(script) or later_command_hides(script, errexit)
                         or SHELL_INSIDE.search(" ".join([script, *args])))


# Whether a command runs tests cannot be told from its text: programs wrap programs, and shells expand words. So the rule asks less and misses
# less: a command that MENTIONS a test, wherever, needs a test summary in its log, or the caller's word that it runs none (`--runs-no-tests`).
# Names such as `test-utils`, `tests/x`, `--test-threads` or `unit-test` are other words. The shell's own `test -f x` is not told apart: where a
# word is a command and where an argument is again a question about what the shell would do.
_BEFORE, _AFTER = r"(?:\$\{[^{}\s]{0,200}[-=+?/]|(?<![\w./-])(?:\./)?|:-)", r"(?![\w./-])"        # `${T-test}` too
MENTIONS_TESTS = re.compile(r"pytest|py\.test|(?:\b|-[a-zA-Z]*m)unittest(?:-parallel)?\b(?!-)|(?<![\w./-])--test(?![\w./-])|" + _BEFORE + "(?:test|nextest)" + _AFTER)
ALIASES = re.compile(_BEFORE + r"(?:ts?|te?st?|tes|c?it|sit?|(?:clean-)?install-(?:ci-?)?(?:t|te|tes|test)?)" + _AFTER)        # of cargo and npm


def looks_like_tests(cmd: list[str]) -> bool:
    text = " ".join(cmd[1:] if cmd[:1] == ["test"] else cmd)        # the program `test` itself
    # as written; without quotes and line continuations (`te"st"`); and with `\n` in a quoted text as the space it becomes
    for t in (text, re.sub(r"\\\n|[\\'\"]", "", text), re.sub(r"\\[nrt]", " ", text)):
        if MENTIONS_TESTS.search(t) or (ALIASES.search(t) and re.search("cargo|npm|yarn", t)):
            return True
    return False


def unseen(tests: dict, runs_no_tests: bool = False) -> str:
    """Said with every acceptance that rests on the exit status alone."""
    return "" if tests["suites"] else (" The caller declared that the command runs no tests." if runs_no_tests else "") \
        + " No test summary was seen: this shows that the command exited 0, not that any test ran."


PIPELINE_FLAG = ("pipeline-without-pipefail: the exit status may be the last stage's, masking an "
                 "earlier failure (run the command directly, or set pipefail)")      # records quote this text: do not reword it


def derive_flags(command: list[str], log: str, tests: dict, exit_status: int, markers: list[str], pre: dict, post: dict,
                 runs_no_tests: bool = False) -> list[str]:
    """Every flag that follows from the command line, its log and the two tree fingerprints. `record run` uses it to
    decide; `record check` recomputes it, so a record whose flags disagree with its own evidence is detectable."""
    flags = []
    # A summary in the log proves this was a test run, whatever the command is called: a wrapper script or a test binary
    # run directly has no "test" in it. The command's words matter only when there is no summary to read.
    if tests["suites"] == 0 and not runs_no_tests and looks_like_tests(command):
        flags.append("vacuous: no test summary was recognised (libtest, nextest, pytest and unittest are understood), so it is "
                     "not shown that any test ran")
    elif tests["suites"] > 0 and tests["passed"] + tests["failed"] == 0:
        flags.append("vacuous: a test run executed no tests (ignored, xfailed and filtered tests do not count)")
    plain = COLOUR.sub("", log)         # the stored log keeps its colours
    if len(RUNNING.findall(plain)) > len(RESULT.findall(plain)):
        flags.append("unfinished: a suite announced its tests but never reported a result, so some of them may not have run")
    if tests["passed"] == 0 and tests["filtered_out"] > 0:
        flags.append("filtered: every test was filtered out")
    if tests["any_suite_failed"] and exit_status == 0:
        flags.append("inconsistent: a suite reported FAILED but the command exited 0")
    for marker in markers:
        if re.search(marker, ""):
            flags.append(f"intended-gate-not-reached: {marker!r} also matches an empty output, so it shows nothing")
        elif not (re.search(marker, log) or re.search(marker, plain)):      # not re.M: older records were judged so
            flags.append(f"intended-gate-not-reached: output never matched {marker!r}; a test can pass or "
                         "fail without reaching the branch it claims to cover")
    if masked_pipeline(command):
        flags.append(PIPELINE_FLAG)
    if pre["tree_sha256"] != post["tree_sha256"] or pre["head"] != post["head"]:
        flags.append("source changed while the command ran: the result does not describe either tree")
    return flags


def self_digest(rec: dict) -> str:
    """sha256 of the record without this field. It lives INSIDE the record, so whoever edits the record can recompute
    it: accident detection only, never authenticity."""
    body = {k: v for k, v in rec.items() if k != "self_digest"}
    return hashlib.sha256(json.dumps(body, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


MARKER_MAX = 400        # characters of one --expect-marker, when it is recorded and when it is checked


def cmd_record_run(a: argparse.Namespace) -> int:
    if not a.command:
        print("record run: give the command after `--`", file=sys.stderr)
        return EXIT_ERROR
    if "/" in a.task or a.task in ("", ".", ".."):
        raise SystemExit(f"record run: --task names the record's file, so it cannot be {a.task!r}")
    for m in a.expect_marker or []:         # before the command runs: afterwards its result would be lost
        if len(m) > MARKER_MAX:
            raise SystemExit(f"record run: an --expect-marker of {len(m)} characters; {MARKER_MAX} is the most `record check` accepts")
        try:
            re.compile(m)
        except re.error as exc:
            raise SystemExit(f"record run: --expect-marker {m!r} is not a regular expression: {exc}")
    cwd = Path(a.cwd or ".").resolve()
    root = toplevel(cwd)
    for ext in ("log", "json"):         # many repositories ignore `*.log`, but not the record next to it
        if why := inside_tree(root, os.path.join(a.out, f"{a.task}.1.{ext}")):
            raise SystemExit(f"record run: {why}")
    out = Path(a.out).resolve()        # the record stores the log's path: it must not depend on the checker's cwd
    out.mkdir(parents=True, exist_ok=True)
    pre = fingerprint(root)
    # Creating the log reserves its number: a run that overlaps this one takes the next, and a log left by an interrupted
    # run is never written over.
    n = 0
    while True:
        n += 1
        log_path = out / f"{a.task}.{n}.log"
        if (out / f"{a.task}.{n}.json").exists():
            continue
        try:
            lf = open(log_path, "xb")
            break
        except FileExistsError:
            continue
    started = now()
    with lf:
        # The command's own status is taken from the process, never from a pipeline.
        try:
            p = subprocess.run(a.command, cwd=cwd, stdout=lf, stderr=subprocess.STDOUT)
        except OSError as exc:
            log_path.unlink()           # made just above, and empty
            raise SystemExit(f"record run: the command cannot be started: {exc}")
    finished = now()
    post = fingerprint(root)
    log = log_path.read_text(errors="replace")
    tests = parse_tests(log)
    markers = list(a.expect_marker or [])
    flags = derive_flags(a.command, log, tests, p.returncode, markers, pre, post, a.runs_no_tests)
    toolchain = {}
    for name, cmd in (("rustc", ["rustc", "--version"]), ("python", [sys.executable, "--version"])):
        try:
            toolchain[name] = subprocess.run(cmd, capture_output=True, text=True, timeout=10).stdout.strip()
        except (OSError, subprocess.TimeoutExpired):
            pass
    rec = {
        "schema": SCHEMA_RECORD, "task": a.task, "host": socket.gethostname(),
        "worktree": str(root), "commit": pre["head"], "tree_before": pre, "tree_after": post,
        "command": a.command, "cwd": str(cwd), "toolchain": toolchain, "expect_markers": markers, "runs_no_tests": a.runs_no_tests,
        "started": started, "finished": finished, "exit_status": p.returncode,
        "tests": tests, "flags": flags,
        "log": {"path": str(log_path), "sha256": hashlib.sha256(log_path.read_bytes()).hexdigest()},
        "describes_this_tree_only_while": pre["tree_sha256"],
        "accepted": p.returncode == 0 and not flags,
    }
    rec["self_digest"] = self_digest(rec)
    rec_path = out / f"{a.task}.{n}.json"
    emit(rec, str(rec_path))
    print(f"{'ACCEPTED' if rec['accepted'] else 'NOT ACCEPTED'}: exit={p.returncode} "
          f"tests(passed={tests['passed']} failed={tests['failed']} ignored={tests['ignored']} "
          f"filtered={tests['filtered_out']}) flags={flags or 'none'}" + (unseen(tests, a.runs_no_tests) if rec["accepted"] else ""))
    if any(f.startswith("vacuous: no test summary") for f in flags):
        print("hint: the command mentions a test. If it is not meant to run any, say so with --runs-no-tests; the record then says it too")
    if any(f.startswith("intended-gate-not-reached: output") for f in flags) and any(re.search(m, log, re.M) for m in markers if not re.search(m, log)):
        print("hint: in --expect-marker, ^ and $ are the start and end of the whole output; begin the pattern with (?m) to make them those of a line")
    print(f"record: {rec_path}")
    print(f"record sha256: {hashlib.sha256(rec_path.read_bytes()).hexdigest()}  (keep this, or seal the directory, "
          "somewhere the record's editor cannot reach: it is what `record check --expect-digest/--sealed-by` compares against)")
    if p.returncode != 0:
        return p.returncode
    return EXIT_OK if rec["accepted"] else EXIT_REJECTED


_FIELD_TYPES = {"host": str, "worktree": str, "commit": str, "exit_status": int, "accepted": bool, "flags": list,
                "tests": dict, "log": dict, "tree_before": dict, "command": list}


def record_shape_problems(r: dict) -> list[str]:
    out = [f"{k}: expected {t.__name__}" for k, t in _FIELD_TYPES.items()
           if not isinstance(r.get(k), t) or (t is int and isinstance(r.get(k), bool))]
    if isinstance(r.get("log"), dict) and not all(isinstance(r["log"].get(k), str) for k in ("path", "sha256")):
        out.append("log: needs string path and sha256")
    if isinstance(r.get("tree_before"), dict) and not isinstance(r["tree_before"].get("tree_sha256"), str):
        out.append("tree_before: needs tree_sha256")
    return out


STRICTER = ("the command has a pipeline that may hide a failure, and the record does not say so: it was written by an earlier version of this "
            "tool, whose rule was looser, or edited since. Run the command again")


STRICTER_TESTS = ("the command mentions a test but its log has no test summary, and the record does not say so: it was written by an earlier version of "
                  "this tool, whose rule was looser, or edited since. Run the command again")
EARLIER = (STRICTER, STRICTER_TESTS)


def record_consistency_problems(r: dict, log: str) -> list[str]:
    """Level 2: recompute everything that follows from the record's own bound evidence."""
    out = []
    if r["accepted"] != (r["exit_status"] == 0 and not r["flags"]):
        out.append(f"accepted={r['accepted']} contradicts exit_status={r['exit_status']} and flags={r['flags']}")
    tests = parse_tests(log)
    if r["tests"] != tests:
        out.append("the recorded test counts differ from what the hash-bound log says")
    after = r.get("tree_after") if isinstance(r.get("tree_after"), dict) else r["tree_before"]
    v2 = r.get("schema") == SCHEMA_RECORD
    if not v2 and any(k in r for k in ("self_digest", "expect_markers", "runs_no_tests")):
        out.append("a /1 record carrying /2-only fields (self_digest, expect_markers or runs_no_tests): a relabelled /2 record")
    if r.get("describes_this_tree_only_while") not in (None, r["tree_before"].get("tree_sha256")):
        out.append("describes_this_tree_only_while differs from tree_before.tree_sha256")
    if isinstance(r["tree_before"].get("head"), str) and r["commit"] != r["tree_before"]["head"]:
        out.append("commit differs from tree_before.head")
    markers = r.get("expect_markers") or []
    if not isinstance(markers, list) or not all(isinstance(m, str) and len(m) <= MARKER_MAX for m in markers):
        raise ValueError("expect_markers must be a list of short strings")
    if not isinstance(declared := r.get("runs_no_tests", False), bool):
        raise ValueError("runs_no_tests must be true or false")
    derived = derive_flags(r["command"], log, tests, r["exit_status"], markers, r["tree_before"], after, declared)
    missing = [f for f in derived if f not in r["flags"]]
    if PIPELINE_FLAG in missing:
        missing.remove(PIPELINE_FLAG)
        out.append(STRICTER)
    if (unsaid := [f for f in missing if f.startswith("vacuous: no test summary")]) and not any(f.startswith("vacuous") for f in r["flags"]):
        missing.remove(unsaid[0])
        out.append(STRICTER_TESTS)
    if missing:
        out.append(f"flag(s) the evidence implies are absent from the record: {[m.split(':')[0] for m in missing]}")
    # an earlier version could be stricter in what it took for a test run; such a record is refused all the same
    extra = [f for f in r["flags"] if f not in derived and not (f.startswith("vacuous: no test summary") and tests["suites"] == 0 and not declared) and not (f == PIPELINE_FLAG and any(map(has_pipe, r["command"]))) and not (not v2 and f.startswith("intended-gate-not-reached"))]
    if extra:
        out.append(f"flag(s) the evidence does not support: {[e.split(':')[0] for e in extra]}")
    if v2:
        if not isinstance(r.get("self_digest"), str) or r["self_digest"] != self_digest(r):
            out.append("the record does not match its own self_digest (edited after it was written, by a tool that did not recompute it)")
    return out


def _seal_state(d: Path, manifest: str) -> tuple[int, str, dict]:
    """(rc, message, entries) for a seal check, shared by `seal verify` and `record check --sealed-by`."""
    try:
        return _seal_state_or_raise(d, manifest)
    except OSError as exc:
        return EXIT_SEAL, f"NOT SEALED: {exc.filename} cannot be read", {}


def _seal_state_or_raise(d: Path, manifest: str) -> tuple[int, str, dict]:
    if "/" in manifest or manifest in ("", ".", ".."):
        return EXIT_SEAL, ("REFUSED: --manifest must be a plain file name inside the sealed directory, not a path "
                           f"(got {manifest!r}); pass the directory as the first argument and only the manifest's name here"), {}
    mp = d / manifest
    if mp.is_symlink() or not mp.is_file():
        return EXIT_SEAL, "NOT SEALED: no manifest" + (" (it is a link)" if mp.is_symlink() else ""), {}
    try:
        lines = mp.read_text().splitlines()
    except (OSError, UnicodeDecodeError):
        return EXIT_SEAL, "NOT SEALED: manifest is unreadable or not text", {}
    m = re.match(r"# files=(\d{1,12})$", lines[0]) if lines else None
    if not m:
        return EXIT_SEAL, "NOT SEALED: manifest has no file count", {}
    entries = {}
    for ln in lines[1:]:
        if not ln.strip():
            continue
        h, _, n = ln.partition("  ")
        entries[n] = h
    problems = []
    if int(m.group(1)) != len(entries):
        problems.append(f"manifest count {m.group(1)} != entries {len(entries)}")
    if not entries:
        problems.append("the seal covers no files")
    on_disk = seal_files(d, manifest)
    for n in on_disk:
        if (d / n).is_symlink():
            problems.append(f"symlink: {shown(n)}")
        elif n not in entries:
            problems.append(f"extra (not sealed): {shown(n)}")
        elif hashlib.sha256((d / n).read_bytes()).hexdigest() != entries[n]:
            problems.append(f"changed: {shown(n)}")
    for n in entries:
        if n not in on_disk:
            problems.append(f"missing: {shown(n)}")
    if problems:
        return EXIT_SEAL, "NOT SEALED: " + "; ".join(problems[:10]) + (f" (+{len(problems)-10} more)" if len(problems) > 10 else ""), entries
    return EXIT_OK, f"SEAL OK: files={len(entries)}", entries


def cmd_record_check(a: argparse.Namespace) -> int:
    try:
        raw = Path(a.file).read_bytes()
        r = json.loads(raw)
        assert r.get("schema") in SCHEMAS_RECORD
    except (OSError, ValueError, AssertionError, AttributeError) as exc:
        print(f"UNKNOWN: cannot read a verification record from {a.file}: {exc}", file=sys.stderr)
        return EXIT_ERROR
    bad = record_shape_problems(r)
    if bad:
        print(f"UNKNOWN: not a well-formed verification record ({'; '.join(bad[:4])})", file=sys.stderr)
        return EXIT_ERROR
    if r["host"] != socket.gethostname():
        print(f"WRONG_HOST: recorded on {r['host']}")
        return EXIT_WRONG_HOST
    logp = Path(r["log"]["path"])
    if not logp.is_file() or hashlib.sha256(logp.read_bytes()).hexdigest() != r["log"]["sha256"]:
        print("STALE: the evidence log is missing or was modified after the record was written")
        return EXIT_STALE
    wt = recorded_worktree(r.get("worktree"))
    if wt is None:
        print("UNKNOWN: the record's worktree is not an absolute path", file=sys.stderr)
        return EXIT_ERROR
    if not (wt / ".git").exists():
        print(f"STALE: worktree {wt} no longer exists on this host")
        return EXIT_STALE
    cur = fingerprint(wt)
    if cur["head"] != r["commit"] or cur["tree_sha256"] != r["tree_before"]["tree_sha256"]:
        print(f"STALE: the tree is no longer the one this ran against ({r['commit'][:9]} -> {cur['head'][:9]})")
        return EXIT_STALE
    if (a.expect_digest is not None and not a.expect_digest.strip()) or (a.sealed_by is not None and not a.sealed_by.strip()):
        print("UNKNOWN: --expect-digest / --sealed-by was given but empty; an empty value is not evidence", file=sys.stderr)
        return EXIT_ERROR
    import signal
    limit = os.environ.get("ICN_EVIDENCE_RECOMPUTE_TIMEOUT", "10")
    if not re.fullmatch(r"[1-9][0-9]{0,5}", limit):      # 0 would switch the limit off
        print("ERROR: ICN_EVIDENCE_RECOMPUTE_TIMEOUT must be a whole number of seconds from 1 to 999999", file=sys.stderr)
        return EXIT_ERROR

    def _timeout(*_):
        raise TimeoutError(f"recomputation exceeded {limit} s (an expect_markers pattern from the record may be pathological)")
    old = signal.signal(signal.SIGALRM, _timeout)
    signal.alarm(int(limit))
    try:
        inconsistent = record_consistency_problems(r, logp.read_text(errors="replace"))
    except (TimeoutError, ValueError, TypeError, KeyError, AttributeError, IndexError, re.error, RecursionError) as exc:
        print(f"UNKNOWN: the record's content cannot be recomputed ({type(exc).__name__}: {str(exc)[:120]})", file=sys.stderr)
        return EXIT_ERROR
    finally:
        signal.alarm(0)
        signal.signal(signal.SIGALRM, old)
    if any(p not in EARLIER for p in inconsistent):
        print("INCONSISTENT: the record contradicts its own evidence: " + "; ".join(inconsistent))
        print("assurance: level 1 of 5 (structurally valid only); NOT internally consistent")
        return EXIT_REJECTED
    level, lines = 2, []
    if a.expect_digest is not None or a.sealed_by is not None:
        got = hashlib.sha256(raw).hexdigest()
        if a.expect_digest is not None:
            want = a.expect_digest.strip().lower()
            if got != want:
                print(f"INTEGRITY-MISMATCH: the record's sha256 {got[:16]}... is not the independently retained digest {want[:16]}...")
                return EXIT_SEAL
            lines.append("integrity: VERIFIED against the digest you supplied (--expect-digest)")
        if a.sealed_by is not None:
            d = Path(a.sealed_by).resolve()
            rc, msg, entries = _seal_state(d, a.manifest)
            if rc != EXIT_OK:
                print(f"INTEGRITY-NOT-VERIFIED: {msg}")
                return EXIT_SEAL
            try:
                rel = Path(a.file).resolve().relative_to(d).as_posix()
            except ValueError:
                print("INTEGRITY-NOT-VERIFIED: the record is not inside the sealed directory")
                return EXIT_SEAL
            if entries.get(rel) != got:
                print(f"INTEGRITY-NOT-VERIFIED: {rel} is not in the seal, or its sealed digest differs")
                return EXIT_SEAL
            lines.append(f"integrity: VERIFIED by seal {d.name}/{a.manifest} ({msg}); the log is "
                         f"{'covered' if (str(logp.resolve()).startswith(str(d) + os.sep)) else 'NOT in this seal (it is bound only by the record)'}")
        level = 3
        lines.append("  (this command cannot tell whether that digest or seal is independent of whoever edited the record: a seal created next to an edited record verifies it. Independence is your claim, not a checked fact)")
    else:
        lines.append("integrity: NOT verified: no independently retained digest was supplied (--expect-digest, or --sealed-by DIR [--manifest NAME])")
    legacy_weak = r.get("schema") != SCHEMA_RECORD and level < 3
    if legacy_weak:
        lines.append("legacy /1 record: it has no self_digest, so edits that keep exit_status, accepted and flags consistent are NOT detectable at level 2; "
                     "a /2 record relabelled /1 looks the same. Only level 3 protects it")
    eff = 1 if legacy_weak else level
    if a.require_assurance and eff < a.require_assurance:
        print(f"MISSING-REQUIRED-EVIDENCE: assurance level {eff} of 5 reached, {a.require_assurance} required" + (" (a legacy /1 record counts as level 1 without independent evidence)" if legacy_weak else ""))
        for ln in lines:
            print(ln)
        return EXIT_UNKNOWN
    if inconsistent:            # said only here, after the digest: a record known to be edited is reported as that
        print("NOT ACCEPTED by the present rules: " + "; ".join(inconsistent))
        print(f"assurance: level {3 if level == 3 else 1} of 5")
        return EXIT_REJECTED
    if not r["accepted"]:
        print(f"NOT ACCEPTED when recorded: exit={r['exit_status']} flags={r['flags']}")
        print(f"assurance: level {level} of 5")
        return EXIT_REJECTED
    print("VALID: the record describes the current tree and was accepted." + unseen(r["tests"], r.get("runs_no_tests", False)))
    legacy = "" if r.get("schema") == SCHEMA_RECORD else " (legacy /1 record: no self_digest, markers not recomputable)"
    print(f"assurance: level {level} of 5 - " + ("integrity matches the digest or seal you supplied (its independence is not checked)" if level == 3 else
          "internally consistent (recomputed from its hash-bound log and its own fields)") + legacy)
    for ln in lines:
        print(ln)
    print("provenance: not authenticated (level 4 unavailable: no signing infrastructure)")
    print("reproduction: not reproduced (level 5 is never claimed by this command)")
    return EXIT_OK


# ----------------------------------------------------------------------------- ci-classify

def classify_ci(doc: dict) -> dict:
    if isinstance(doc, list):
        doc = {"checks": doc, "required": None}
    if doc.get("observation_error"):
        last = doc.get("last_known_checks") or []
        return {"verdict": "UNKNOWN",
                "rows": [{"name": c["name"], "result": "LAST_KNOWN_" + str(c.get("bucket", "?")).upper(),
                          "detail": "stale: the observation source failed after this was seen"} for c in last],
                "notes": [f"UNKNOWN: the observation source failed ({doc['observation_error']}). "
                          "Earlier findings are kept above as last-known, never as current. Not healthy."],
                "not_a_merge_verdict": "readiness is the icn-merge-pr outcome"}
    default_branch = doc.get("default_branch")
    base = doc.get("base")
    required = doc.get("required")
    checks = doc.get("checks") or []
    pr_head = doc.get("pr_head_sha")
    notes: list[str] = []
    rows = []
    unbound: list[str] = []
    verdict = "PASS_ALL"

    def worsen(v: str) -> None:
        nonlocal verdict
        order = ["PASS_ALL", "PASS_UNBOUND", "PENDING", "NOT_QUALIFIED", "STALE_HEAD", "FAIL", "UNKNOWN"]
        if order.index(v) > order.index(verdict):
            verdict = v

    if required is None or (isinstance(required, list) and not required):
        worsen("UNKNOWN")
        why = ("required set could not be resolved" if required is None
               else "the required set is empty")
        if base and default_branch and base != default_branch:
            why += f"; the PR targets {base!r}, not the default branch {default_branch!r}, so the "
            why += "default branch's protection says nothing about it"
        notes.append(f"UNKNOWN: {why}. Readiness is unknown, not green.")
        required = []
    by_name: dict[str, list[dict]] = {}
    for c in checks:
        if c.get("bucket") == "pass" and str(c.get("state") or "SUCCESS").upper() not in ("SUCCESS", "PASS"):
            c = {**c, "bucket": f"pass, but state {c['state']}"}       # the two contradict each other
        by_name.setdefault(c["name"], []).append(c)

    def deciding(occ: list[dict]) -> dict:
        """Several runs may share a name (re-runs, matrix): the WORST one decides, never "the last listed"."""
        order = ["pass", "pending", "skipping", "cancel", "fail"]
        return max(occ, key=lambda x: order.index(x.get("bucket")) if x.get("bucket") in order else len(order))
    for name in required:
        occ = by_name.get(name, [])
        if not occ:
            rows.append({"name": name, "result": "MISSING", "detail": "required check never reported"})
            worsen("PENDING")
            continue
        c = deciding(occ)
        bucket = c.get("bucket")
        # every occurrence is checked, so the order of the input cannot hide a stale or unbound one
        head = next((x["head_sha"] for x in occ if x.get("head_sha") and pr_head and x["head_sha"] != pr_head), None)
        if bucket == "pass" and (not pr_head or any(not x.get("head_sha") for x in occ)):
            unbound.append(name)
        if head:
            rows.append({"name": name, "result": "STALE_HEAD", "detail": f"reported for {head[:9]}, PR head is {pr_head[:9]}"})
            worsen("STALE_HEAD")
        elif bucket == "pass":
            rows.append({"name": name, "result": "PASS", "detail": ""})
        elif bucket == "fail":
            rows.append({"name": name, "result": "FAIL", "detail": ""})
            worsen("FAIL")
        elif bucket == "pending":
            rows.append({"name": name, "result": "PENDING", "detail": ""})
            worsen("PENDING")
        elif bucket in ("skipping", "cancel"):
            rows.append({"name": name, "result": "NOT_QUALIFIED",
                         "detail": f"{bucket}: the check did not verify this change"})
            worsen("NOT_QUALIFIED")
        else:
            rows.append({"name": name, "result": "UNKNOWN", "detail": f"unrecognised bucket {bucket!r}"})
            worsen("UNKNOWN")
    if unbound:
        worsen("PASS_UNBOUND")
        notes.append("PASS_UNBOUND: " + ", ".join(unbound) + " passed, but no check/PR head SHA is bound to "
                     "the result, so it cannot be shown to describe the current head. Re-query with the head.")
    for need in doc.get("claim_requires") or []:
        occ = by_name.get(need) or []
        c = deciding(occ) if occ else None
        other = next((x["head_sha"] for x in occ if x.get("head_sha") and pr_head and x["head_sha"] != pr_head), None)
        why = ("absent" if not c else str(c.get("bucket")) if c.get("bucket") != "pass" else
               f"a result is for another head, {other[:9]}" if other else
               "passed, but not bound to a head SHA" if not pr_head or any(not x.get("head_sha") for x in occ) else None)
        if why:
            notes.append(f"claim not supported: {need!r} is not shown to have passed on this head "
                         f"({why}); do not state that area was verified")
            worsen("NOT_QUALIFIED")
    other_red = sorted(n for n, occ in by_name.items() if n not in required and deciding(occ).get("bucket") not in ("pass", "pending", "skipping"))
    if other_red:
        notes.append("not required, but not passing: " + ", ".join(other_red))
    return {"verdict": verdict, "rows": rows, "notes": notes,
            "not_a_merge_verdict": "readiness is the icn-merge-pr outcome"}


def ci_problems(doc) -> list[str]:
    """Why these checks cannot be classified. A required set that is null or [] is an answer (unknown); any other non-list is a mistake."""
    if isinstance(doc, list):
        doc = {"checks": doc}
    bad = misshapen(doc, "input", required="texts?", checks="list?", last_known_checks="list?", claim_requires="texts?",
                    pr_head_sha="str?", base="str?", default_branch="str?")
    return bad or [x for k in ("checks", "last_known_checks") for n, c in enumerate(doc.get(k) or [], 1)
                   for x in misshapen(c, f"{k} {n}", name="text", bucket="str?", head_sha="str?")]


CI_EXIT = {"PASS_ALL": 0, "PASS_UNBOUND": 15, "PENDING": 10, "NOT_QUALIFIED": 11, "STALE_HEAD": 12, "FAIL": 13, "UNKNOWN": 14}


def cmd_ci_classify(a: argparse.Namespace) -> int:
    try:
        doc = json.loads(Path(a.file).read_text() if a.file != "-" else sys.stdin.read())
    except (OSError, ValueError) as exc:
        print(f"cannot read input: {exc}", file=sys.stderr)
        return EXIT_ERROR
    if bad := ci_problems(doc):
        print("cannot classify: " + "; ".join(bad[:4]), file=sys.stderr)
        return EXIT_ERROR
    res = classify_ci(doc)
    print(json.dumps(res, indent=2))
    return CI_EXIT[res["verdict"]]


# ----------------------------------------------------------------------------- scope / ownership

_CLASS = re.compile(r"\[([!^]?)(\]?(?:\[[:.=]\w{1,12}[:.=]\]|[^\]/])*)\]")


def class_re(m: re.Match) -> str:
    """A `[..]` in a pattern: the character class it means to a shell, or those same characters as a file name (`[id].ts`)."""
    neg, body = m.groups()
    cls = "[" + ("^/" if neg else "") + re.sub(r"([\\\[\]^&~|])", r"\\\1", body) + "]"
    try:
        if not body or "[" in body:             # empty, or a named class such as [[:alpha:]]
            raise re.error("not a plain class")
        re.compile(cls)
    except re.error:
        cls = "[^/]"                             # cannot be read exactly: any one character
    return f"(?:{cls}|{re.escape(m.group(0))}|{re.escape(m.group(0).translate(_LITERAL))})"


def glob_re(pattern: str, wide: bool = False) -> re.Pattern:
    """`*`, `**` and `?`; every other character is itself. `wide` also reads `[..]`, generously: right for finding a possible
    conflict, wrong for an allow-list, where a pattern must never admit more than it says."""
    i, out = 0, ""
    while i < len(pattern):
        if pattern.startswith("**/", i):
            out += "(?:.*/)?"; i += 3
        elif pattern.startswith("**", i):
            out += ".*"; i += 2
        elif pattern[i] == "*":
            out += "[^/]*"; i += 1
        elif pattern[i] == "?":
            out += "[^/]"; i += 1
        elif wide and (m := _CLASS.match(pattern, i)):
            out += class_re(m); i = m.end()
        elif wide and ord(pattern[i]) in _LITERAL:      # a bracket on its own, as in `[[...slug]]`
            out += f"[{re.escape(pattern[i])}{pattern[i].translate(_LITERAL)}]"; i += 1
        else:
            out += re.escape(pattern[i]); i += 1
    return re.compile("^(?:" + out + r")\Z", re.S)


HIDDEN, HIDDEN_GONE = "hidden", "hidden deletion"      # stand where git gives a two-letter status


def changed_paths(root: Path) -> list[tuple[str, str]]:
    """(status, path) of everything that differs from HEAD. A rename counts as a deletion and an addition."""
    raw = git(root, "status", "--porcelain", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=none")
    return [(e[:2], e[3:]) for e in raw.split("\0") if len(e) > 3] + [(HIDDEN_GONE if now_is == GONE else HIDDEN, n) for n, now_is in hidden_edits(root)]


def stands_in(root: Path, path: str) -> str | None:
    """What is on disk where `path` used to be: `git rm --cached` keeps the file, a directory may have taken its place, or a file or a
    link that of its directory. git knows nothing of that content."""
    for up in reversed(Path(path).parents[:-1]):
        if os.path.lexists(root / up) and (os.path.islink(root / up) or not os.path.isdir(root / up)):
            return str(up)
    return path if os.path.lexists(root / path) else None


def recovery(status: str, path: str, root: Path) -> str:
    """How to preserve a change that is out of scope. Staged and unstaged edits are saved apart: `git diff HEAD` alone shows nothing of
    a staged edit whose working file was put back. No command that discards anything is given, on purpose: whether everything was
    saved cannot be told from a status letter (nested repositories, submodules, links, hidden edits, filters)."""
    q = shlex.quote(path)
    if status == "??":
        return f"untracked: inspect before removing; it may be another session's file ({q})"
    if status == HIDDEN_GONE:
        return (f"the file is missing, and git is told not to show it (skip-worktree or assume-unchanged): {q}. "
                f"Only if the deletion is yours and unwanted: git show :{q} gives the content back")
    if status == HIDDEN:
        return (f"git is told to pass over edits to this file (skip-worktree or assume-unchanged), so no diff shows them: copy {q} "
                "to a safe place before anything else; another session's edits must be left alone")
    name = path.replace("%", "%25").replace("/", "%2F") + ".patch"      # one name per path, or a second file overwrites the first
    same = " ".join((*GIT, "--literal-pathspecs diff"))      # as strict as this tool's own look, or a patch could be empty where it saw an edit
    save = [f"{same} {c}--no-color --binary --no-ext-diff --no-textconv --ignore-submodules=none HEAD -- {q} > <evidence-dir>/{shlex.quote(kind + name)}"
            for c, kind in (("", "worktree."), ("--cached ", "staged."))]
    new = stands_in(root, path) if "D" in status else None
    where = f"git records a deletion, but {shlex.quote(new)} is on disk and the patches may not hold its content: copy that by hand first. " if new else ""
    if status == "AD":
        return (f"{where}the file was added and is gone again from the working tree: only the index still has it. "
                f"Preserve it, into a new evidence directory and from the top of the worktree: {save[1]}")
    return (where
            + f"Preserve, into a new evidence directory and from the top of the worktree: {save[0]} && {save[1]} ; "
            "the patches do not hold nested repositories, submodule content, edits git is told to pass over, or what a filter removes, so look at "
            "what is on disk before you undo anything. Another session's edits must be left alone.")


def cmd_scope(a: argparse.Namespace) -> int:
    root = toplevel(Path(a.repo or "."))
    allowed = [glob_re(p + "**" if p.endswith("/") else p) for p in (p.removeprefix("./") for p in a.allow)]
    inside, outside = [], []
    for status, path in changed_paths(root):
        (inside if any(r.match(path) for r in allowed) else outside).append((status, path))
    res = {"worktree": str(root), "allowed": a.allow, "in_scope": [p for _, p in inside],
           "out_of_scope": [{
               "path": p, "status": s.strip(), "recovery": recovery(s, p, root)}
               for s, p in outside]}
    print(json.dumps(res, indent=2))
    return EXIT_OUT_OF_SCOPE if outside else EXIT_OK


def literal_prefix(p: str) -> str:
    m = re.search(r"[*?\[]", p)
    return p[: m.start()] if m else p


def glob_reaches_below(glob: str, directory: str) -> bool:
    """Could `glob` match something BENEATH `directory`? Segment by segment; undecidable cases answer yes."""
    def go(gs: list[str], ds: list[str]) -> bool:
        if not gs:
            return False
        if not ds:
            return True
        if gs[0] == "**":
            return go(gs[1:], ds) or go(gs, ds[1:])
        if "**" in gs[0]:
            return True
        return bool(glob_re(gs[0], wide=True).match(ds[0])) and go(gs[1:], ds[1:])
    return go(glob.split("/"), directory.split("/"))


def spellings(pattern: str) -> list[str]:
    """The pattern with `{a,b}` written out, plus the pattern itself (a file name may hold braces; those are given as _LITERAL). A pattern with a backslash,
    a range such as `{1..3}`, too many alternatives or an absurd length is cut at its first special character and owns everything that starts the same way."""
    if "\\" in pattern or re.search(r"\{[^{}]*\.\.[^{}]*\}", pattern) or (len(pattern) > 500 and re.search(r"[*?\[{]", pattern)):
        return [re.split(r"[*?\[{\\]", pattern)[0] + "**"]
    done, todo = [pattern], [pattern]
    while todo:
        p = todo.pop()
        m = re.search(r"\{([^{}]*,[^{}]*)\}", p)
        if not m:
            done.append(p)
            continue
        todo += [p[:m.start()] + x + p[m.end():] for x in m.group(1).split(",")]
        if len(todo) + len(done) > 200:
            return [pattern.split("{")[0] + "**"]
    return [p.replace("{", "{".translate(_LITERAL)).replace("}", "}".translate(_LITERAL)) for p in done]


def paths_overlap(a: str, b: str, is_file=lambda p: False) -> bool:
    """Could the two patterns name one file? Unsure cases answer yes."""
    return any(_overlap(x, y, is_file) for x in spellings(a) for y in spellings(b))


def with_below(p: str) -> str:
    """`crates/icn-*/` means everything beneath, as in `scope`. (A plain `crates/icn-core/` owns that anyway.)"""
    return p + "**" if p.endswith("/") and literal_prefix(p) != p else p


def _overlap(a: str, b: str, is_file) -> bool:
    """`is_file` says whether a literal path is known to be a plain file, which has nothing beneath it."""
    a, b = posixpath.normpath(with_below(a)), posixpath.normpath(with_below(b))
    if {".", "/", "//"} & {a, b}:   # the worktree root owns everything in it, and `/` everything there is
        return True
    ga, gb = bool(re.search(r"[*?\[]", a)), bool(re.search(r"[*?\[]", b))
    if not ga and not gb:
        return a == b or a.startswith(b.rstrip("/") + "/") or b.startswith(a.rstrip("/") + "/")
    if ga and not gb:
        return bool(glob_re(a, wide=True).match(b)) or (not is_file(b) and glob_reaches_below(a, b))
    if gb and not ga:
        return bool(glob_re(b, wide=True).match(a)) or (not is_file(a) and glob_reaches_below(b, a))
    # two globs: cannot decide exactly; report overlap when their literal prefixes are compatible
    pa, pb = literal_prefix(a), literal_prefix(b)
    return pa.startswith(pb) or pb.startswith(pa)


def same_place(a, b) -> bool:
    """Do two recorded directories name one place? Absolute paths are compared after resolving links, `.`, `..` and
    trailing slashes; a path that does not exist here resolves as far as it can. Relative ones only by spelling."""
    pa, pb = recorded_worktree(a), recorded_worktree(b)
    if pa is None or pb is None:
        return a == b
    return os.path.realpath(pa) == os.path.realpath(pb)


# A resolved path is literal: its `[`, `*` and so on must not be read as a pattern, so they get stand-ins.
_LITERAL = {ord(c): 0xE000 + n for n, c in enumerate("*?[]{}\\")}
_BACK = {v: chr(k) for k, v in _LITERAL.items()}


def _real(path) -> str:
    """The absolute place `path` leads to, links followed; "/" (which owns everything) when they cannot be followed."""
    try:
        real = os.path.realpath(path, strict=True)
    except (FileNotFoundError, NotADirectoryError):
        real = os.path.realpath(path)
    except OSError:
        return "/"
    return real.translate(_LITERAL)


LINKS_LIMIT = 500_000       # entries looked at below one directory


class Links:
    """Every link below the directories that the tasks' patterns lead to, by the place it really is. Ignored ones count: a task can
    write through them too. A directory is looked through when a pattern first reaches it, also outside the worktrees."""
    def __init__(self) -> None:
        self.to: dict[str, str] = {}
        self.seen: set[str] = set()
        self.too_large: list[str] = []

    def look_below(self, place: str) -> None:
        if place == "/" or not self.seen.isdisjoint([place, *map(str, Path(place).parents)]):
            return
        top = place.translate(_BACK)
        try:
            if not stat.S_ISDIR(os.stat(top).st_mode):
                return
        except (FileNotFoundError, NotADirectoryError):
            return
        self.seen.add(place)

        def fail(exc: OSError):
            raise exc
        left = LINKS_LIMIT
        for d, dirs, files in os.walk(top, onerror=fail):
            left -= len(dirs) + len(files)
            if left < 0:
                self.too_large.append(top)
                return
            for f in (os.path.join(d, n) for n in dirs + files):
                try:
                    is_link = stat.S_ISLNK(os.lstat(f).st_mode)
                except FileNotFoundError:       # gone since it was listed
                    continue
                if is_link:
                    self.to[f.translate(_LITERAL)] = _real(f)


def places(pattern: str, wt: Path, links: Links) -> list[str]:
    """The absolute pattern, and every other way to say where its files really are. Whoever owns a link, or may match one
    with a wildcard, is taken to own all that it leads to."""
    def head(p: str) -> str:        # the part before any wildcard: following its links is exact
        lit = literal_prefix(p)
        return lit if lit == p else lit[:lit.rfind("/") + 1]
    found, top = [], _real(wt)
    # `app/[id]` is a pattern, and also the name of a directory that is owned with all beneath it
    for p in dict.fromkeys(with_below(q) for p in spellings(pattern) for q in ([p] if re.search(r"[*?]", p) else [p, p.translate(_LITERAL)])):
        base = _real(str(wt / head(p)).translate(_BACK))
        found += [posixpath.join(top, p), base if head(p) == p or base == "/" else base + "/" + p[len(head(p)):]]
    seen, whole = set(found), set()
    for p in found:                 # grows while it is read: what a link leads to may hold further links
        norm = posixpath.normpath(p)
        at, lit = posixpath.normpath(head(p)) + "/", literal_prefix(norm)
        if norm == lit or norm == lit + "**" and lit.endswith("/"):
            whole.add(_real(literal_prefix(p).translate(_BACK)))       # owned with all beneath it, so a link into it adds nothing
        at, lit = at.translate(_LITERAL), lit.translate(_LITERAL)
        links.look_below(_real(head(p).translate(_BACK)))
        for link, to in links.to.items():
            if to in seen or not (link.startswith(lit) or lit.startswith(link)) or at.startswith(link + "/"):
                continue
            if not whole.isdisjoint([to, *map(str, Path(to).parents)]):
                continue
            if paths_overlap(p, link, _is_file):
                found.append(to)
                seen.add(to)
    return list(dict.fromkeys(found))


def meet(xs: list[str], ys: list[str]) -> bool:
    """Do two tasks' places overlap? The same answer as paths_overlap on every pair, but quick when there are thousands of plain paths."""
    def plain(ps: list[str]) -> set[str]:
        return {posixpath.normpath(p) for p in ps if literal_prefix(p) == p}
    px, py = plain(xs), plain(ys)
    if any(not other.isdisjoint([p, *map(str, Path(p).parents)]) for mine, other in ((px, py), (py, px)) for p in mine):
        return True
    gx, gy = ([p for p in ps if literal_prefix(p) != p] for ps in (xs, ys))
    return any(paths_overlap(a, b, _is_file) for ga, bs in ((gx, ys), (gy, xs)) for a in ga for b in bs)


def _is_file(place: str) -> bool:
    return os.path.isfile(place.translate(_BACK))


def task_problem(t) -> str | None:
    """What keeps a task's ownership from being judged. `"paths": []` is an answer (it writes nothing), a missing list is not."""
    if not isinstance(t, dict) or not isinstance(t.get("id"), str) or not t["id"]:
        return "needs an `id`"
    if recorded_worktree(t.get("worktree")) is None:
        return "`worktree` must be an absolute path"
    if not isinstance(t.get("paths"), list) or not all(isinstance(x, str) and x and "\0" not in x for x in t["paths"]):
        return "`paths` must list what it may write ([] when it writes nothing)"
    if any(x.startswith("~") for x in t["paths"]):
        return "`~` in `paths` is not expanded"
    for x in [*t["paths"], t["worktree"], t.get("cargo_target")]:
        if isinstance(x, str) and x != x.encode(errors="replace").decode():
            return f"not valid text: {x!r}"
    for x in t["paths"]:
        special = re.search(r"[*?\[{\\]", x)
        after = x[: special.start()].rfind("/") + 1 if special else len(x)
        if special and (re.search(r"/\.\.(/|$)|[{,/]\.\.[/,}]", x[after:], re.S) or any(".." in p[after:].split("/") for p in spellings(x))):
            return f"`..` after or within a wildcard has no one meaning: {x!r}"
        if re.search(r"[@!+?*]\(", x):
            return f"extended patterns such as `@(a|b)` are not understood: {x!r}"
    return "; ".join(misshapen(t, "it", agent="str?", cargo_target="str?")) or None


def cmd_ownership(a: argparse.Namespace) -> int:
    try:
        tasks = json.loads(Path(a.file).read_text())["tasks"]
    except (OSError, ValueError, KeyError, TypeError) as exc:
        print(f"cannot read tasks: {exc}", file=sys.stderr)
        return EXIT_ERROR
    bad = [f"task {n}: {why}" for n, t in enumerate(tasks if isinstance(tasks, list) and tasks else [None], 1) if (why := task_problem(t))]
    if bad:
        print("ownership cannot be judged: " + "; ".join(bad), file=sys.stderr)
        return EXIT_ERROR
    conflicts, not_checked, owned = [], [], []
    links = Links()
    for t in tasks:                 # where each path really is; in a worktree that is not on this host, where it is written to be
        wt = Path(t["worktree"])
        try:
            if not wt.is_dir() and str(wt) not in not_checked:
                not_checked.append(str(wt))
            owned.append([(p, places(p, wt, links)) for p in t["paths"]])
        except OSError as exc:
            print(f"ownership cannot be judged: {exc.filename} may hold links that cannot be seen: {exc}", file=sys.stderr)
            return EXIT_ERROR
    if links.too_large:
        print(f"ownership cannot be judged: {', '.join(links.too_large)}: too many files to look through for links", file=sys.stderr)
        return EXIT_ERROR
    def target(t: dict) -> str:         # a relative one is below its own worktree
        return os.path.join(t["worktree"], t["cargo_target"])
    for i in range(len(tasks)):
        for j in range(i + 1, len(tasks)):
            x, y = tasks[i], tasks[j]
            if x.get("cargo_target") and y.get("cargo_target") and same_place(target(x), target(y)):
                conflicts.append({"tasks": [x["id"], y["id"]], "kind": "shared cargo target",
                                  "detail": x["cargo_target"],
                                  "resolve": "serialize the builds, or give each its own target directory"})
            same = same_place(x.get("worktree"), y.get("worktree"))
            for pa, pb in [(pa, pb) for pa, at in owned[i] for pb, bt in owned[j]      # whichever worktrees they are named in
                           if meet(at, bt)]:
                at = f"in {x.get('worktree')}" if same else f"({x.get('worktree')} and {y.get('worktree')} lead to one place)"
                conflicts.append({"tasks": [x["id"], y["id"]], "kind": "overlapping writers", "detail": f"{pa} vs {pb} {at}",
                                  "resolve": "name one owner, or order the tasks; the coordinator integrates"})
            if same and x.get("agent") and x.get("agent") == y.get("agent"):
                conflicts.append({"tasks": [x["id"], y["id"]], "kind": "same agent twice in one worktree",
                                  "detail": x["agent"], "resolve": "merge into one task"})
    out = {"conflicts": conflicts}
    if not_checked:
        out["links_not_checked"] = {"worktrees": not_checked, "why": "not on this host, so only the spelling of the paths was compared"}
    print(json.dumps(out, indent=2))
    return EXIT_OWNERSHIP if conflicts else EXIT_OK


# ----------------------------------------------------------------------------- review / session / lifecycle

SCHEMA_REVIEW = "icn-review-binding/1"


def _independent(reviewer, author) -> bool:
    who = [str(x or "").strip().lower().lstrip("@") for x in (reviewer, author)]
    return all(who) and who[0] != who[1]


def cmd_review_bind(a: argparse.Namespace) -> int:
    if not a.reviewer.strip():
        print("review bind: --reviewer must name someone", file=sys.stderr)
        return EXIT_ERROR
    root = toplevel(Path(a.repo or "."))
    if why := inside_tree(root, a.out):
        raise SystemExit(f"review bind: {why}")
    fp = fingerprint(root)
    rec = {"schema": SCHEMA_REVIEW, "created_at": now(), "reviewer": a.reviewer, "author": a.author or "",
           "worktree": str(root), "head": fp["head"], "tree_sha256": fp["tree_sha256"],
           "scope": a.scope or "", "findings": a.findings or [],
           "counts_as_independent": _independent(a.reviewer, a.author),
           "note": "binds findings to this head only; agreement by another reviewer is not verification"}
    emit(rec, a.out)
    return EXIT_OK


def cmd_review_check(a: argparse.Namespace) -> int:
    try:
        r = json.loads(Path(a.file).read_text())
        if bad := misshapen(r, "review", schema="text", head="text", tree_sha256="text", reviewer="str?", author="str?", scope="str?", findings="strs"):
            raise ValueError("; ".join(bad))
        if r["schema"] != SCHEMA_REVIEW:
            raise ValueError("not a review binding")
    except (OSError, ValueError) as exc:
        print(f"UNKNOWN: unreadable review binding: {exc}", file=sys.stderr)
        return EXIT_ERROR
    wt = recorded_worktree(r.get("worktree"))
    if wt is None:
        print("UNKNOWN: the review binding's worktree is not an absolute path", file=sys.stderr)
        return EXIT_ERROR
    if not (wt / ".git").exists():
        print(f"STALE: worktree {wt} no longer exists on this host, so what was reviewed cannot be compared")
        return EXIT_STALE
    cur = fingerprint(wt)
    if cur["head"] != r["head"] or cur["tree_sha256"] != r["tree_sha256"]:
        print(f"STALE: the review examined {r['head'][:9]}; the tree is now {cur['head'][:9]}"
              f"{' (dirty)' if cur['dirty'] else ''}. Re-review the delta or the whole change.")
        return EXIT_STALE
    said = r["findings"]
    what = (f"scope: {r.get('scope') or 'not recorded'}; findings ({len(said)}): {' | '.join(said) or 'none'}; "
            "whether they are resolved is not checked")
    if not (r.get("counts_as_independent") is True and _independent(r.get("reviewer"), r.get("author"))):
        print(f"VALID for this tree but NOT independent: the reviewer is the author, or one of them was not recorded; {what}")
        return EXIT_REJECTED
    names = "independent by the two names given, which is all that can be checked"
    if cur["dirty"]:
        print(f"PARTIAL: the review is of head {cur['head'][:9]} PLUS uncommitted changes, which are still there: it is no review of that head alone, "
              f"nor of a commit made from it; {names}; {what}")
        return EXIT_PARTIAL
    print(f"VALID: independent review of the current head ({names}); {what}")
    return EXIT_OK


SESSION_STATES = ("registered-local", "registered-remote", "registered-host-unknown", "observed", "unavailable",
                  "stale", "completed", "interrupted", "unknown")


def _norm_host(h) -> str:
    """Case and a trailing dot are not identity. A domain suffix is handled by _host_rel."""
    return str(h or "").strip().lower().rstrip(".")


def _is_ip(h: str) -> bool:
    """IP-LIKE, so that it is never matched by name: IPv4, IPv6, and any all-numeric dotted name ("1.2.3.4.5")."""
    h = h.strip("[]")
    return bool(re.fullmatch(r"[0-9.]+", h)) or (":" in h and bool(re.fullmatch(r"[0-9a-f:.]+", h)))


def _canon_host(h) -> str:
    """Normalised spelling: case, trailing dot, brackets and IPv6 compression are not identity."""
    h = _norm_host(h).rsplit("@", 1)[-1].strip("[]")       # `user@host` names the host
    if ":" in h:
        try:
            return ipaddress.ip_address(h.split("%")[0]).compressed
        except ValueError:
            pass
    return h


def _is_loopback(h: str) -> bool:
    if h == "localhost" or h.endswith(".localhost"):
        return True
    try:
        return ipaddress.ip_address(h.split("%")[0]).is_loopback
    except ValueError:
        return False


def _host_rel(a, b) -> str:
    """How two host spellings relate: "same" (equal after normalisation), "possible" (they COULD name one machine:
    a short name and a DNS name that share a first label, an address and a name, or any loopback spelling, which means "the
    registrant's own machine"), "distinct", or "unknown" (a host is absent). Two different dotted names, and two different
    addresses, are taken as two machines ("10.0.0.1"/"10.0.0.10", "web.prod.example"/"web.stg.example"), although one machine can
    have several of either; the relation is deliberately not transitive, so a short name is `possible` with both while the two
    DNS names stay `distinct`."""
    a, b = _canon_host(a), _canon_host(b)
    if not a or not b:
        return "unknown"
    if _is_loopback(a) or _is_loopback(b):
        return "possible"
    if a == b:
        return "same"
    if _is_ip(a) or _is_ip(b):
        return "distinct" if _is_ip(a) and _is_ip(b) else "possible"
    if "." not in a and "." in b and b.split(".")[0] == a:
        return "possible"
    if "." not in b and "." in a and a.split(".")[0] == b:
        return "possible"
    return "distinct"


def _host_eq(a, b) -> bool:
    """STRICT equality for checks that must be run on the machine that wrote the record (gethostname() is stable
    on one machine): case and a trailing dot only. A DNS name is not the bare name."""
    a, b = _canon_host(a), _canon_host(b)
    return bool(a) and a == b


def _norm_path(p) -> str:
    n = posixpath.normpath(str(p))
    return "/" + n.lstrip("/") if n.startswith("//") else n


def _local_user() -> str:
    try:
        import pwd
        return pwd.getpwuid(os.getuid()).pw_name
    except (ImportError, KeyError, OSError):
        return os.environ.get("USER", "")


def _probe_git(real: str) -> dict:
    """Canonical git worktree identity of a LOCAL directory: the absolute git dir (unique per linked worktree,
    stable across a rename or a symlinked spelling) and the common dir (the repository)."""
    try:
        p = subprocess.run(["git", "-C", real, "rev-parse", "--path-format=absolute", "--absolute-git-dir",
                            "--git-common-dir"], capture_output=True, text=True, timeout=15, stdin=subprocess.DEVNULL, env=git_env())
    except (OSError, subprocess.SubprocessError):
        return {}
    lines = p.stdout.split("\n")
    if p.returncode != 0 or len(lines) < 2 or not lines[0] or not lines[1]:
        return {}
    return {"git_dir": os.path.realpath(lines[0]), "common_dir": os.path.realpath(lines[1])}


def resolve_worktree(s: dict, this_host, _cache: dict | None = None) -> dict:
    """Separate WHAT WAS SUPPLIED from what can be OBSERVED. The local filesystem is consulted only for a
    session on the local host (and a `~` is expanded only for the local user). A remote path is never resolved
    here: its symlinks, home and renames are unknowable from this machine. Whatever cannot be established is
    reported in `uncertainty`, not guessed."""
    wt, host = s.get("worktree"), s.get("host")
    out = {"host": host, "user": s.get("user"), "supplied": wt if isinstance(wt, str) else repr(wt)}
    if not isinstance(wt, str) or not wt.strip():
        return {**out, "resolution": "empty", "lexical": None, "uncertainty": "no worktree path supplied"}
    rel = _host_rel(host, this_host)
    # Was the observation made on another machine? The short and the full name of this one are both this one.
    me = socket.gethostname()
    named = not any(_is_ip(h) or _is_loopback(h) for h in map(_canon_host, (this_host, me)))
    elsewhere = bool(this_host) and not _host_eq(this_host, me) and not (named and _host_rel(this_host, me) == "possible")
    local = rel == "same" and not elsewhere
    p = wt.removesuffix("\n")       # otherwise as given: a directory's name may end in a space
    if "\0" in p:
        return {**out, "resolution": "invalid", "lexical": None, "uncertainty": "the path contains a NUL byte and cannot name a directory"}
    if p.startswith("~"):
        head, _, rest = p.partition("/")
        if not local:
            return {**out, "resolution": "home-unresolved", "lexical": p,
                    "uncertainty": "home-directory shorthand on a host whose filesystem is not observable here"}
        if head != "~" or (s.get("user") and s["user"] != _local_user()):
            return {**out, "resolution": "home-unresolved", "lexical": p,
                    "uncertainty": "the home directory of that user is not known on this host"}
        p = posixpath.join(os.path.expanduser("~"), rest) if rest else os.path.expanduser("~")
    if not p.startswith("/"):
        return {**out, "resolution": "relative-unresolved", "lexical": p,
                "uncertainty": "relative path: the directory it is relative to is not recorded"}
    lex = _norm_path(p)
    out["lexical"] = lex
    if not local:
        why = ("this host's name is unknown, so locality cannot be established" if not this_host else
               "session host is absent" if not host else
               "the observation says it was made on a host other than the one this runs on" if elsewhere and rel == "same" else
               "session host might be this host (short name or loopback alias) but that is not established" if rel == "possible" else
               "session host is not this host")
        return {**out, "resolution": "remote-unresolved",
                "uncertainty": f"{why}: no filesystem lookup was made; symlinks and renames are not resolved"}
    key = (p,)                  # not `lex`: with a link in it, `a/link/..` is not `a`
    if _cache is not None and key in _cache:
        return {**out, **_cache[key]}
    try:
        os.stat(p)
    except FileNotFoundError:
        res = {"resolution": "missing", "uncertainty": "the path does not exist: a moved or renamed worktree cannot be matched by path"}
    except PermissionError:
        res = {"resolution": "inaccessible", "uncertainty": "the path (or a parent) cannot be read by this user"}
    except OSError as exc:
        res = {"resolution": "inaccessible", "uncertainty": f"stat failed: {exc.__class__.__name__}"}
    else:
        real = os.path.realpath(p)
        res = {"resolution": "local-resolved", "resolved": real}
        g = _probe_git(real)
        if g:
            res.update(g)
        else:
            res["uncertainty"] = "not a git checkout (or not readable by git): identified by resolved path only"
    if _cache is not None:
        _cache[key] = res
    return {**out, **res}


def _tail(p: str) -> str:
    """What a path says of the directory whatever its start may be: `~/w`, `~ann/w`, `./w` and `w/` all end in `w`; `~` and `.` say nothing."""
    n = posixpath.normpath((p.partition("/")[2] if p.startswith("~") else p) or ".")
    return "" if n == "." else n.strip("/")


def _could_alias(a: dict, b: dict) -> str | None:
    """A reason two UNRESOLVED identities might be one worktree, or None. Home-shorthand/relative paths match an
    absolute path whose tail equals the remainder; a missing path may be the old name of a moved worktree."""
    for x, y in ((a, b), (b, a)):
        lx, ly = x.get("lexical"), y.get("lexical")
        if not lx or not ly:
            continue
        if x["resolution"] in ("home-unresolved", "relative-unresolved"):
            tail, other = (_tail(v) for v in (lx, ly))
            if ly.startswith("/") and (not tail or f"{ly.rstrip('/')}/".endswith(f"/{tail}/")):
                return f"{lx} could be the same directory as {ly} (home/relative shorthand cannot be resolved)"
            if not ly.startswith("/") and (not tail or not other or f"/{other}/".endswith(f"/{tail}/")):
                return f"{lx} could be the same directory as {ly} (neither says what it is relative to)"
        if ly.startswith(lx.rstrip("/") + "/") and not (x.get("resolved") and y.get("resolved")):
            return f"{ly} is inside {lx}: whether it is the same worktree or one of its own could not be examined"
        if x["resolution"] == "missing" and y["resolution"] == "local-resolved" and posixpath.basename(lx) == posixpath.basename(ly):
            return f"{lx} no longer exists and {ly} has the same name: a moved or renamed worktree cannot be excluded"
    return None


def compare_worktrees(a: dict, b: dict) -> tuple[str, str]:
    """("same"|"distinct"|"undetermined", why) for two identities ALREADY known to be on one host."""
    ga, gb = a.get("git_dir"), b.get("git_dir")
    if ga and gb:
        if ga == gb:
            same_spelling = a.get("lexical") == b.get("lexical")
            return "same", ("identical path" if same_spelling else "same canonical git worktree reached by different path spellings (symlink, rename or alias)")
        return "distinct", "different git worktrees" + (" of one repository" if a.get("common_dir") == b.get("common_dir") else "")
    if a.get("resolved") and b.get("resolved"):
        return ("same", "same resolved path") if a["resolved"] == b["resolved"] else ("distinct", "different resolved paths")
    if a.get("supplied") != b.get("supplied") and any(not x.get("resolved") and ".." in str(x.get("supplied")).split("/") for x in (a, b)):
        return "undetermined", "a path that could not be resolved holds `..`: after a link it leads elsewhere than its spelling says"
    if a.get("lexical") and a.get("lexical") == b.get("lexical"):
        ra, rb = a.get("resolution"), b.get("resolution")
        if "relative-unresolved" in (ra, rb):
            return "undetermined", "identical relative path, but the directory it is relative to is not recorded"
        if "home-unresolved" in (ra, rb):
            ua, ub = a.get("user"), b.get("user")
            if not (ua and ua == ub):
                return "undetermined", "identical home-relative path, but the user (and so the home directory) is not the same or not recorded"
        return "same", "identical normalized path on the same host"
    why = _could_alias(a, b)
    if why:
        return "undetermined", why
    return "distinct", "different paths; equivalence through symlinks or renames could not be examined" if (
        a.get("resolution") != "local-resolved" or b.get("resolution") != "local-resolved") else "different paths"


# A value outside these is a mistake in the input. Passed over, it would read as "nothing known" or as "still running".
SESSION_VALUES = {"ended": ("clean", "abnormal", None), "registration": ("ok", "failed", None), "observed": (True, False, None),
                  "source_reachable": (True, False, None)}


def classify_session(doc: dict) -> dict:
    if not isinstance(doc, dict):
        raise SystemExit("session-state: the input is not an object")
    here = doc.get("this_host")
    ttl = doc.get("stale_after_s", 900)
    if "now" not in doc:
        raise SystemExit("session-state needs `now` (epoch seconds): without it staleness cannot be judged")
    bad = misshapen(doc, "input", sessions="list", this_host="str?")
    if bad := bad or [x for n, s in enumerate(doc["sessions"], 1) for x in misshapen(s, f"session {n}", id="text", host="str?", registration="str?", ended="str?", resumed_from="str?")
                      + [f"session {n}: `{k}` must be {' or '.join(map(json.dumps, ok))}" for k, ok in SESSION_VALUES.items()
                         if isinstance(s, dict) and json.dumps(s.get(k)) not in map(json.dumps, ok)]]:
        raise SystemExit("session-state: " + "; ".join(bad[:4]))
    now_ts = doc["now"]
    if isinstance(now_ts, bool) or not isinstance(now_ts, (int, float)) or not math.isfinite(now_ts):
        raise SystemExit("session-state: `now` must be a finite number (epoch seconds)")
    number = lambda v: isinstance(v, (int, float)) and not isinstance(v, bool) and math.isfinite(v)
    if not number(ttl) or ttl < 0:
        raise SystemExit("session-state: `stale_after_s` must be a finite number of seconds")
    out = []
    for s in doc.get("sessions", []):
        host = s.get("host")
        reg = s.get("registration")      # "ok" | "failed" | None
        last = s.get("last_seen")
        end = s.get("ended")             # "clean" | "abnormal" | None
        if end == "clean":
            st, why = "completed", "ended cleanly"
        elif end == "abnormal":
            st, why = "interrupted", "ended abnormally; its work is not finished"
        elif reg == "ok" and last is None:
            st, why = "stale", "registered but no last_seen: freshness cannot be shown, so it is not treated as live"
        elif reg == "ok" and (not number(last) or last - now_ts > CLOCK_SKEW_S):
            st, why = "stale", "last_seen is not a time before `now` (milliseconds instead of seconds?), so freshness cannot be shown"
        elif reg == "ok" and now_ts - last > ttl:
            st, why = "stale", f"registered but silent for {now_ts - last}s (limit {ttl}s)"
        elif reg == "ok" and (not _norm_host(host) or not _norm_host(here)):
            st, why = "registered-host-unknown", "registration succeeded but the session host or this host is not named: locality is unknown"
        elif reg == "ok":
            rl = _host_rel(host, here)
            st, why = (("registered-local", "registration succeeded") if rl == "same" else
                       ("registered-remote", "registration succeeded") if rl == "distinct" else
                       ("registered-host-unknown", "registration succeeded, but the session host only POSSIBLY names this host (short name or loopback alias)"))
        elif s.get("observed"):
            st, why = "observed", "seen through evidence (files, processes) without a registration"
            if number(last) and now_ts - last > ttl:
                why += f"; it was last seen {now_ts - last}s ago (limit {ttl}s), so it may be over"
        elif s.get("source_reachable") is False:
            st, why = "unavailable", "the source that could answer is unreachable; absence is NOT shown"
        else:
            st, why = "unknown", "no registration and no observation"
        if reg == "failed" and st in ("unknown", "unavailable", "observed"):
            why += "; a failed registration does not mean there is no session"
        out.append({"id": s.get("id"), "host": host, "state": st, "why": why})
    # worktree identity: supplied path vs what can be observed; certain conflicts vs undetermined ones
    # Only a session that ended cleanly is known to have let go of its worktree. One that is stale, interrupted or unknown may
    # still hold it, so it is compared too, and can give a possible conflict.
    live = ("registered-local", "registered-remote", "registered-host-unknown", "observed")
    cache: dict = {}
    entries = []
    for s, o in zip(doc.get("sessions", []), out):
        if o["state"] != "completed" and s.get("worktree") is None:
            o.setdefault("uncertainty", []).append("no worktree is recorded, so a conflict with this session cannot be seen")
        elif o["state"] != "completed":
            ident = resolve_worktree(s, here, cache)
            o["worktree_identity"] = {k: v for k, v in ident.items() if v is not None}
            if ident.get("uncertainty"):
                o.setdefault("uncertainty", []).append(ident["uncertainty"])
            entries.append((s, o, ident))
    before = {s.get("id"): s.get("resumed_from") for s in doc["sessions"]}
    state = {o["id"]: o["state"] for o in out}
    def taken_over(s: dict) -> set:
        """The interrupted sessions this one continues, directly or through others that were interrupted too."""
        seen, at = set(), s.get("resumed_from")
        while at not in seen and state.get(at) == "interrupted":
            seen.add(at); at = before.get(at)
        return seen
    for i in range(len(entries)):
        for j in range(i + 1, len(entries)):
            (si, oi, xi), (sj, oj, xj) = entries[i], entries[j]
            if si.get("id") in taken_over(sj) or sj.get("id") in taken_over(si):
                continue        # it took over from the one that was interrupted
            hi, hj = _norm_host(si.get("host")), _norm_host(sj.get("host"))
            hrel = _host_rel(hi, hj)
            if hrel in ("same", "possible"):
                if hrel == "possible" and (xi.get("resolution") == "invalid" or xj.get("resolution") == "invalid"):
                    continue
                verdict, why = compare_worktrees(xi, xj)
                if hrel == "possible" and verdict == "same":
                    verdict, why = "undetermined", f"{why}, but the two host spellings ({hi!r}, {hj!r}) only POSSIBLY name one machine"
                elif hrel == "possible" and verdict == "undetermined":
                    why += f" (host spellings {hi!r} and {hj!r} only possibly name one machine)"
                elif hrel == "possible":
                    continue
            elif hrel == "distinct":
                continue
            else:       # an absent host: the same path MAY be the same machine
                verdict, why = compare_worktrees(xi, xj)
                if verdict == "same":
                    verdict, why = "undetermined", f"{why}, but a session host is absent so the machine is not established"
            if verdict == "same" and (idle := [o for o in (oi, oj) if o["state"] not in live]):
                verdict, why = "undetermined", f"{why}, and it is not known whether {' and '.join(str(o['id']) for o in idle)} ({', '.join(o['state'] for o in idle)}) still holds it"
            if verdict == "same":
                for o, other in ((oi, oj), (oj, oi)):
                    o["conflict"] = f"worktree {o['worktree_identity'].get('lexical')} is claimed by {sorted([str(o['id']), str(other['id'])])}: {why}"
            elif verdict == "undetermined":
                for o, other in ((oi, oj), (oj, oi)):
                    o.setdefault("possible_conflict", []).append(f"{other['id']}: {why}")
    ids_present = {s.get("id") for s in doc.get("sessions", [])}
    for s, o in zip(doc.get("sessions", []), out):
        if s.get("resumed_from"):
            o["resumed_from"] = s["resumed_from"]
            if s["resumed_from"] not in ids_present:
                o["why"] += f"; resumes {s['resumed_from']}, which is not in this observation (cannot confirm it ended)"
    return {"this_host": here, "now": now_ts, "hosts_in_observation": sorted({str(s.get("host")) for s in doc.get("sessions", [])}),
            "note": "only hosts listed here were observed; a host absent from this list was NOT queried, which is not the same as having no session. "
                    "`conflict` = established; `possible_conflict` = equivalence could not be decided; `uncertainty` = what was not resolved",
            "sessions": out}


def cmd_session_state(a: argparse.Namespace) -> int:
    try:
        doc = json.loads(Path(a.file).read_text())
    except (OSError, ValueError) as exc:
        print(f"cannot read: {exc}", file=sys.stderr)
        return EXIT_ERROR
    try:
        res = classify_session(doc)
    except SystemExit as exc:
        print(str(exc.code), file=sys.stderr)
        return EXIT_ERROR
    except (TypeError, KeyError, AttributeError, ValueError, OverflowError) as exc:
        print(f"session-state: malformed observation: {exc!r}", file=sys.stderr)
        return EXIT_ERROR
    print(json.dumps(res, indent=2))
    return EXIT_OK


LIFECYCLE = [("implemented", ["change_exists"]),
             ("locally_tested", ["record_accepted_for_head"]),
             ("independently_reviewed", ["review_independent_for_head"]),
             ("published", ["remote_head_equals_local"]),
             ("remote_ci_qualified", ["required_checks_pass_on_head"]),
             ("merge_eligible", ["icn_merge_pr_ready"]),
             ("merged", ["merged_on_default_branch"]),
             ("deployed", ["deployment_identity_matches_commit"]),
             ("operationally_accepted", ["operator_acceptance"]),
             ("independently_reproducible", ["reproduced_by_other_party"])]


def cmd_lifecycle(a: argparse.Namespace) -> int:
    try:
        ev = json.loads(Path(a.file).read_text())
    except (OSError, ValueError) as exc:
        print(f"cannot read: {exc}", file=sys.stderr)
        return EXIT_ERROR
    if bad := misshapen(ev, "input", claims="texts?"):
        print("lifecycle: " + "; ".join(bad), file=sys.stderr)
        return EXIT_ERROR
    known = [n for _, needs in LIFECYCLE for n in needs]
    if odd := [k for k in ev if k not in (*known, "claims", "note")]:
        print(f"lifecycle: unknown field(s) {odd}; the evidence flags are {known}", file=sys.stderr)
        return EXIT_ERROR
    highest, blocked = None, []
    for name, needs in LIFECYCLE:
        missing = [n for n in needs if ev.get(n) is not True]
        if missing and not blocked:
            blocked.append({"state": name, "missing": missing})
        elif missing:
            blocked.append({"state": name, "missing": missing})
        elif not blocked:
            highest = name
    order = [n for n, _ in LIFECYCLE]
    rank = order.index(highest) if highest else -1
    unsupported = [c for c in ev.get("claims") or [] if c not in order or order.index(c) > rank]
    print(json.dumps({"highest_supported": highest, "not_yet": blocked, "unsupported_claims": unsupported}, indent=2))
    return EXIT_UNSUPPORTED if unsupported else EXIT_OK


# ----------------------------------------------------------------------------- workspace identity

SCHEMA_WS = "icn-workspace-identity/1"
WS_REQUIRED = ("host", "repository", "worktree", "branch", "commit", "session", "scope", "owner",
               "evidence", "last_observed", "state")


REDACTED = "<userinfo-redacted>"


def _redact_token(tok: str) -> str:
    scheme, rest = (tok.split("://", 1)[0] + "://", tok.split("://", 1)[1]) if "://" in tok else ("", tok)
    if "@" in rest:
        # FAIL CLOSED: everything up to the LAST '@' of the whole token is treated as userinfo. A password may
        # contain '/', '?', '#', ':' or digits, and a token may sit before a '/', so no narrower rule is safe.
        # Price: an '@' in the PATH (`https://h/o/r@v1.git`) also loses the text before it, host included.
        rest = REDACTED + "@" + rest.rsplit("@", 1)[1]
    if scheme:
        authority = rest.split("/", 1)[0]
        hostport = authority.rsplit("@", 1)[-1]
        if hostport.startswith("["):        # [v6] or [v6]:port
            tail = hostport.split("]", 1)[1] if "]" in hostport else None
            bad = tail is None or (tail != "" and not (tail.startswith(":") and tail[1:].isdigit()))
        else:
            bad = ":" in hostport and not hostport.rsplit(":", 1)[1].isdigit()   # "port" that is not a number = user:password
        if bad:
            rest = REDACTED + rest[len(authority):]
    return (scheme + rest).split("?", 1)[0].split("#", 1)[0]


_AUTHORITY_WITH_SPACE = re.compile(r"(://)([^/?#\n]*?@)")


def redact_url(url) -> str:
    """Never let credentials embedded in a remote URL reach an evidence file. A first pass removes userinfo that
    contains whitespace (a password may); then every whitespace-separated token is redacted (so multi-URL or
    multi-line text is covered). Any input type; idempotent. Known residue: `https://user:1234 5678/p` (no '@')
    looks like host:port and is kept."""
    s = "" if url is None else (url.decode("utf-8", "replace") if isinstance(url, bytes) else str(url))
    s = _AUTHORITY_WITH_SPACE.sub(lambda m: m.group(1) + REDACTED + "@", s)
    return " ".join(_redact_token(tok) for tok in s.split())


def _local_identity(root: Path) -> dict:
    """Host, user, supplied path, resolved path and canonical git worktree identity, each as observed HERE."""
    real = os.path.realpath(root)
    g = _probe_git(real)
    return {"user": _local_user(), "worktree_resolved": real,
            **({"git_dir": g["git_dir"], "git_common_dir": g["common_dir"]} if g else {})}


def cmd_identity_snapshot(a: argparse.Namespace) -> int:
    if empty := [f"--{k}" for k in ("session", "scope", "owner", "evidence", "state") if not getattr(a, k).strip()]:
        raise SystemExit(f"identity snapshot: empty: {', '.join(empty)}")
    root = toplevel(Path(a.repo or "."))
    if why := inside_tree(root, a.out):
        raise SystemExit(f"identity snapshot: {why}")
    rec = {"schema": SCHEMA_WS, "host": socket.gethostname(),
           "repository": redact_url(git(root, "config", "--get", "remote.origin.url", check=False).strip()) or f"local:{root.name}",
           "worktree": str(root), "branch": git(root, "branch", "--show-current").strip() or "(detached)",
           "commit": git(root, "rev-parse", "HEAD").strip(), "session": a.session, "scope": a.scope,
           "owner": a.owner, "evidence": a.evidence, "last_observed": now(), "state": a.state,
           **_local_identity(root)}
    emit(rec, a.out)
    return EXIT_OK


def cmd_identity_check(a: argparse.Namespace) -> int:
    try:
        r = json.loads(Path(a.file).read_text())
    except (OSError, ValueError) as exc:
        print(f"UNKNOWN: unreadable: {exc}", file=sys.stderr)
        return EXIT_ERROR
    if not isinstance(r, dict):
        print("UNKNOWN: the record is not a JSON object", file=sys.stderr)
        return EXIT_ERROR
    problems = [f"missing {k}" for k in WS_REQUIRED if not r.get(k) or isinstance(r[k], str) and not r[k].strip()]
    problems += [f"{k} is not an absolute path" for k in ("worktree_resolved", "git_dir", "git_common_dir") if k in r and recorded_worktree(r[k]) is None]
    problems += [f"{k} is not a text" for k in WS_REQUIRED if r.get(k) and not isinstance(r[k], str)]
    if r.get("schema") != SCHEMA_WS:
        problems.append("wrong schema")
    if r.get("last_observed"):
        try:
            seen = dt.datetime.fromisoformat(str(r["last_observed"]).replace("Z", "+00:00"))
            if (seen if seen.tzinfo else seen.replace(tzinfo=dt.timezone.utc)) > dt.datetime.now(dt.timezone.utc) + dt.timedelta(seconds=CLOCK_SKEW_S):
                problems.append("last_observed is in the future")
        except ValueError:
            problems.append("last_observed is not an ISO timestamp")
    if r.get("worktree") and recorded_worktree(r["worktree"]) is None:
        problems.append("worktree is not an absolute path")
    if r.get("commit") and not re.fullmatch(r"[0-9a-f]{40}|[0-9a-f]{64}", str(r["commit"])):
        problems.append("commit is not a full object id (40 hex digits, or 64 in a SHA-256 repository)")
    if r.get("repository") and redact_url(r["repository"]) != " ".join(str(r["repository"]).split()):
        problems.append("repository contains embedded credentials or userinfo: the record must not be kept")
    if r.get("host") and not _host_eq(r["host"], socket.gethostname()):
        problems.append("recorded on a different host (the name is not echoed: it is operator-supplied text): this host cannot verify the worktree, treat as evidence only")
    if problems:
        print("INVALID: " + "; ".join(problems))
        return EXIT_REJECTED
    print("VALID: complete host-qualified workspace identity (host, supplied path"
          + (", resolved path, canonical git worktree" if r.get("git_dir") else "; no canonical git identity recorded") + "). This is about the record's form: "
          "not checked is whether the worktree still exists or is still at that branch and commit (`frame check` does that)")
    return EXIT_OK


# ----------------------------------------------------------------------------- config identity

SCHEMA_CFG = "icn-config-identity/4"         # earlier ones looked in fewer places
EXIT_PARTIAL = 11
# What a fresh session loads from a checkout. Agents are cached at session start, so a running session
# never sees an edit to any of these; only a session STARTED after the edit does.
CFG_FILES = ("CLAUDE.md", "AGENTS.md", "ops/state/truth/agents.json", "ops/state/truth/skills.json",
             "ops/state/truth/sources.json")
CFG_TREES = (".claude/agents", ".claude/skills", ".claude/rules", ".claude/commands", ".claude/hooks", ".agents/skills",
             ".codex/skills", ".github/agents", ".github/instructions", ".github/prompts", ".cursor/rules", ".gemini/commands")
NESTED_TREE = re.compile(r"(.+/(?:%s))/" % "|".join(map(re.escape, CFG_TREES)))       # the same trees further down: `pkg/.claude/skills`
# The providers whose file names are listed here. Of any other it is not known what it reads.
PROVIDERS = ("claude", "codex", "copilot", "cursor", "gemini")
# SURFACES a session's configuration can come from, and how this tool treats each:
#   covered       content hashed (instruction files, prompt trees, hook scripts, registries, named user files,
#                 @-imported plain files)
#   stat-only     OPT-IN (`--stat-surface NAME=PATH`): only os.stat metadata (exists, size, mtime, mode) is
#                 recorded; the file is NEVER opened. Weak evidence: it shows change, not sameness.
#   not-observed  settings, MCP configuration, hook wiring, memory index unless named: they can carry secrets
#                 and are never read, so a change there is invisible to `config check`. The user's own agents, skills,
#                 rules and commands (`~/.claude/agents` and the like) are not read either.
SURFACES = ("instruction-files", "prompt-trees", "hook-scripts", "registries", "user-files", "imports",
            "settings", "mcp", "hook-wiring", "memory-index", "user-prompt-trees")
ALWAYS_UNOBSERVED = ("settings", "mcp", "hook-wiring")
SENSITIVE_NAME = re.compile(
    r"(^|/)(\.env[^/]*|\.mcp\.json|\.claude\.json|settings(\.local)?\.json|[^/]*(secret|credential|token|passw)[^/]*|"
    r"[^/]*\.(age|pem|key|p12|pfx|keystore|gpg|kdbx)|[^/]*keystore[^/]*|id_(rsa|ed25519|ecdsa|dsa)[^/]*|"
    r"\.netrc|_netrc|\.npmrc|\.pypirc|\.pgpass|\.git-credentials|\.htpasswd|authorized_keys|known_hosts|identity\.json|hosts\.yml)$"
    r"|(^|/)(\.ssh|\.aws|\.gnupg|\.icn|\.kube|\.docker|\.azure|\.config/gh|\.config/gcloud)(/|$)|/var/lib/icn", re.I)
SKIPPED = "skipped-sensitive"
IMPORT_RE = re.compile(r"(?<![\w`@/])@((?:\\ |[^\s\\])+)")
IMPORT_PLAIN = re.compile(r"[\w.~/@-]*[\w-]")      # the part before any punctuation of the sentence around it


def _sensitive(f) -> bool:
    """True when the SPELLING or the RESOLVED target looks secret-bearing. Such a file is never opened."""
    try:
        return bool(SENSITIVE_NAME.search(str(f))) or bool(SENSITIVE_NAME.search(os.path.realpath(f)))
    except (OSError, ValueError):
        return True


def _hash_file(f: Path) -> str:
    """sha256 of a file, streamed. A sensitive-looking file is NOT opened (SKIPPED); an unreadable one is a
    different state from any readable one (UNREADABLE), not a crash."""
    if _sensitive(f):
        return SKIPPED
    h = hashlib.sha256()
    try:
        with open(f, "rb") as fh:
            for chunk in iter(lambda: fh.read(1 << 20), b""):
                h.update(chunk)
    except (OSError, ValueError):
        return UNREADABLE
    return h.hexdigest()


UNREADABLE = "UNREADABLE"
LIMITS = ("count-limit", "depth-limit", "not-utf-8")     # what lies beyond was not looked at, so its absence shows nothing


def _tree_digest(root: Path, rel: str, skipped: list | None = None, linked: list | None = None) -> str | None:
    """Digest of every file and link under a tree. A sensitive-looking file contributes its NAME only (never
    opened; listed in `skipped`); a file that cannot be read makes the WHOLE tree UNREADABLE, so sameness is never
    claimed over content that could not be read. A linked file contributes its target's content as well as the link
    text. A linked directory is not traversed: it is listed in `linked`, which makes its surface partial."""
    try:
        return _tree_digest_or_raise(root / rel, rel, skipped, linked)
    except OSError:                 # a directory that cannot be listed, or a file that cannot be looked at
        return UNREADABLE


def _tree_digest_or_raise(base: Path, rel: str, skipped: list | None, linked: list | None) -> str | None:
    if not is_kind(base, stat.S_ISDIR):
        return None
    h = hashlib.sha256()
    for f in (p for p in walk(base) if p.is_symlink() or is_kind(p, stat.S_ISREG)):
        name = raw(f.relative_to(base))
        if f.is_symlink():      # the target text (a retargeted link is a change), then the content it leads to
            h.update(name + b"\0L" + raw(os.readlink(f)))
            if _sensitive(f):
                (skipped if skipped is not None else []).append(f"{rel}/{f.relative_to(base)}")
                h.update(b"\0S")
            elif is_kind(f, stat.S_ISDIR):
                (linked if linked is not None else []).append(f"{rel}/{f.relative_to(base)}")
                h.update(b"\0D")
            elif is_kind(f, stat.S_ISREG):
                d = _hash_file(f)
                if d == UNREADABLE:
                    return UNREADABLE
                h.update(b"\0F" + (b"x" if f.stat().st_mode & 0o111 else b"-") + d.encode())
            else:
                h.update(b"\0M")        # dangling, or not a plain file: nothing a session could load
            continue
        d = _hash_file(f)
        if d == UNREADABLE:
            return UNREADABLE
        if d == SKIPPED:
            (skipped if skipped is not None else []).append(f"{rel}/{f.relative_to(base)}")
        h.update(name + b"\0" + (b"x" if f.stat().st_mode & 0o111 else b"-") + d.encode())
    return h.hexdigest()


def _hash_if_file(f: Path) -> str | None:
    """None when there is no such file; UNREADABLE when that cannot be seen."""
    try:
        return _hash_file(f) if is_kind(f, stat.S_ISREG) else None
    except PermissionError:
        return UNREADABLE


# Every provider's names, whatever --provider says: an extra file can only cause a report of change, a missing one hides it.
INSTR_NAMES = ("CLAUDE.md", "CLAUDE.local.md", "AGENTS.md", "AGENTS.override.md", "GEMINI.md", "copilot-instructions.md", ".cursorrules")


UNLISTED_KEY = "(a directory that cannot be listed)"
LINKED_LIMIT = 20000        # entries looked at in linked directories outside the checkout; beyond it the surface is partial


def _linked_instruction_files(root: Path, links: list[str], direct: dict, trees: set) -> dict:
    """Instruction files below linked directories, each under the path that goes through the link: git lists the link only.
    The prompt trees met on the way are added to `trees`, also `pkg/.claude/skills` when `pkg/.claude` itself is the link."""
    found, left, rroot = {}, LINKED_LIMIT, Path(os.path.realpath(root))
    queue = [(rel, ()) for rel in links]
    for rel, chain in queue:
        real = Path(os.path.realpath(root / rel))
        try:
            for head, _, rest in (k.partition("/") for k in CFG_TREES):
                if rel.endswith("/" + head) and is_kind(root / rel / rest, stat.S_ISDIR):
                    trees.add(f"{rel}/{rest}")
            if real == rroot or real in chain or not is_kind(real, stat.S_ISDIR):
                continue
            if real.is_relative_to(rroot):      # known already under its own name
                at = real.relative_to(rroot).as_posix() + "/"
                found.update({f"{rel}/{k[len(at):]}": d for k, d in direct.items() if k.startswith(at)})
                continue
            def fail(exc: OSError):
                raise exc
            for d, dirs, files in os.walk(real, onerror=fail):
                if ".git" in dirs:
                    dirs.remove(".git")
                left -= len(dirs) + len(files)
                if left < 0:
                    found["(linked directories)"] = "count-limit"
                    return found
                here = f"{rel}/{Path(d).relative_to(real).as_posix()}".removesuffix("/.")
                queue += [(f"{here}/{n}", (*chain, real)) for n in dirs if os.path.islink(os.path.join(d, n))]
                trees.update(m.group(1) for n in dirs if (m := NESTED_TREE.fullmatch(f"{here}/{n}/")))
                found.update({f"{here}/{n}": h for n in files if n in INSTR_NAMES and (h := _hash_if_file(Path(d) / n))})
        except OSError:
            found[f"{rel} (a linked directory that cannot be listed)"] = UNREADABLE
    return found


def _every_name(root: Path, unlisted: list) -> tuple[list[str], list[str]]:
    """(every file git sees, nested repositories): tracked, untracked and ignored, since a session loads an ignored file like any other.
    Of a repository inside this one (a submodule, a clone, a worktree) git lists the directory only, so it is asked again there. If there
    is no usable repository in it after all, git would answer for the outer one: then the directory itself is read."""
    names, nested, queue = set(), [], [""]
    for at in queue:
        try:
            if at and git(root / at, "rev-parse", "--show-prefix").strip():
                names.update(p.relative_to(root).as_posix() for p in walk(root / at) if p.is_symlink() or not p.is_dir())
                continue
            said = git(root / at, "ls-files", "-z", "--cached", "--others", unlisted=unlisted)
        except (SystemExit, OSError) as exc:
            if not at:
                raise
            unlisted.append(str(exc))       # a nested repository that is broken: what it holds is unknown
            continue
        for r in said.split("\0"):
            if not r:
                continue
            r = (at + r).rstrip("/")
            try:
                inside = stat.S_ISDIR(os.lstat(root / r).st_mode)       # git names a directory only when it does not look inside
            except (FileNotFoundError, NotADirectoryError):     # deleted, or its directory is a file now
                inside = False
            except OSError as exc:
                unlisted.append(str(exc))
                continue
            if inside:
                nested.append(r); queue.append(r + "/")
            else:
                names.add(r)
    return sorted(names), sorted(nested)


def _instruction_files(root: Path, listed: list[str], trees: set) -> dict:
    """Every instruction file (INSTR_NAMES) a session started here could load: nested ones in the checkout (tracked, untracked or
    git-ignored), those below linked directories and in nested repositories, and those in each ancestor directory. `listed` is every name git has."""
    found = {}
    for rel in listed:
        if Path(rel).name in INSTR_NAMES and (d := _hash_if_file(root / rel)):
            found[rel] = d
    links = [r for r in listed if os.path.islink(root / r)]
    found.update(_linked_instruction_files(root, links, dict(found), trees))
    for anc in root.parents:
        for n in (*INSTR_NAMES, ".claude/CLAUDE.md"):
            f = anc / n
            if d := _hash_if_file(f):
                found[str(f)] = d
    return found


TRUNCATED_KEY = "(truncated)"


def _imports(root: Path, start: list[Path], depth: int = 5, limit: int = 128) -> dict:
    """@-imported files named by the instruction files (followed transitively). Plain files inside the checkout
    or the user's home are hashed; a name that looks secret-bearing (spelling or resolved target) is recorded as
    skipped and NEVER opened; a missing target is recorded as missing. Bounded in depth and count; hitting a bound
    records TRUNCATED_KEY, so the surface is reported partial instead of silently shortened."""
    found: dict = {}
    try:
        rroot, home = root.resolve(), Path.home().resolve()
    except (OSError, RuntimeError):
        return {TRUNCATED_KEY: "unresolvable root"}
    queue = [(f, 0) for f in start]
    seen = set()
    while queue:
        f, d = queue.pop(0)
        if f in seen:           # by its spelling: `../x` means another file next to a link than next to what the link leads to
            continue
        seen.add(f)
        if d >= depth:
            found[TRUNCATED_KEY] = "depth-limit"
            continue
        try:
            with open(f, "rb") as fh:
                raw = fh.read(1 << 20)          # at most 1 MiB is scanned for imports
                text = raw.decode("utf-8", "replace")
                if fh.read(1):
                    found[TRUNCATED_KEY] = "count-limit"
                elif b"\0" in raw or text.encode("utf-8", "replace") != raw:      # another encoding: an `@` or the name after it is not read right
                    found.setdefault(TRUNCATED_KEY, "not-utf-8")
        except (OSError, ValueError):
            continue
        def at(n: str) -> Path:
            return (Path(n).expanduser() if n.startswith("~") else Path(n)) if n.startswith(("/", "~")) else f.parent / n
        def is_file(n: str) -> bool:
            try:
                return bool(n) and is_kind(at(n), stat.S_ISREG)
            except RuntimeError:        # `~` with a name that is no user here
                return False
        def names(token: str):
            """The file names in what follows an `@`: the longest reading that is a file (`my rules.md`, `c++.md` and `node_modules/@x/y.md` whole,
            `x.md),` without what follows it), or else each part, as in `a.md|@b.md|`. An `@` after a letter or `/` splits only as a last resort."""
            read, single = {}, set()
            def whole(text: str) -> tuple[str, str | None]:
                if text not in read:
                    plain = p.group(0) if (p := IMPORT_PLAIN.match(text)) else ""
                    try:
                        read[text] = plain, next((n for n in (text, text.rstrip(".,;:!?)]}'\"*_>"), plain) if is_file(n)), None)
                    except PermissionError:
                        read[text] = plain, text
                return read[text]
            parts, i = re.split(r"(?<![\w/])@", token), 0
            while i < len(parts):
                for n in range(min(len(parts) - i, 6), 1, -1):      # `api-@v1.md` is one name when there is such a file
                    joined = "@".join(parts[i:i + n])
                    if len(joined) < 4096 and (name := whole(joined)[1]) and len(name) > len(parts[i]):
                        yield name
                        while len(name) > len(parts[i]):            # go on after what this name took
                            name = name[len(parts[i]) + 1:]
                            i += 1
                        break
                else:
                    part = parts[i]
                    if part not in single:
                        single.add(part)
                        plain, name = whole(part)
                        if name or "@" not in part:
                            yield name or plain
                        else:
                            for piece in dict.fromkeys(part.split("@")):
                                yield from names(piece)
                i += 1
        for name in (n for m in IMPORT_RE.finditer(text) for n in names(m.group(1).replace("\\ ", " ")) if n):     # none in `@{x}`, `@$1`, `"@/*"`
            if len(found) >= limit:
                found[TRUNCATED_KEY] = "count-limit"
                break
            try:
                tgt = at(name)
                key = str(Path(os.path.normpath(tgt)))
                if os.path.realpath(key) != os.path.realpath(tgt):      # `link/../x.md` is another file than `x.md`
                    key = str(tgt)
                if key in found:
                    continue
                if _sensitive(tgt):
                    found[key] = SKIPPED
                    continue
                real = Path(os.path.realpath(tgt))
                if not (real.is_relative_to(rroot) or real.is_relative_to(home)):
                    found[key] = "skipped-outside-root"
                elif not is_kind(real, stat.S_ISREG):
                    found[key] = "missing"
                else:
                    found[key] = _hash_file(real)
                    if found[key] not in (SKIPPED, UNREADABLE):
                        queue += [(p, d + 1) for p in dict.fromkeys((Path(key), real))]     # its own imports: next to the link and to its target
            except (OSError, ValueError, RuntimeError):
                found[name] = UNREADABLE
    return found


def _stat_meta(path: str) -> dict:
    """os.stat only: the file is never opened or read."""
    try:
        st = os.stat(Path(path).expanduser())
    except FileNotFoundError:
        return {"exists": False}
    except (OSError, ValueError) as exc:
        return {"exists": None, "error": exc.__class__.__name__}
    return {"exists": True, "size": st.st_size, "mtime_ns": st.st_mtime_ns, "mode": oct(st.st_mode & 0o7777)}


def config_identity(root: Path, provider: str, user_files: list[str], stat_surfaces: dict | None = None) -> dict:
    files = {rel: _hash_if_file(root / rel) for rel in CFG_FILES}
    ufiles = {}
    for u in user_files:   # user-level instruction files only; a sensitive-looking one is recorded as skipped, never opened
        f = Path(u).expanduser().absolute()      # the path as given: a link is followed anew on every check
        ufiles[str(f)] = _hash_if_file(f)
    unlisted: list = []
    listed, nested = _every_name(root, unlisted)
    beyond: set = set()               # prompt trees below linked directories
    instr = _instruction_files(root, listed, beyond)
    if unlisted:
        instr[UNLISTED_KEY] = UNREADABLE
    known = any(p in provider.lower() for p in PROVIDERS)
    skipped: list = []
    linked: list = []                 # linked directories whose content was not read
    trees = {k: _tree_digest(root, k, skipped, linked) for k in (*CFG_TREES, *sorted({m.group(1) for m in (NESTED_TREE.match(r + "/") for r in listed) if m} | beyond))}
    readable = lambda v: bool(v) and v not in (SKIPPED, UNREADABLE)
    # A relative import is looked for next to the file as named and, if that is a link, next to what it leads to.
    try:
        rules = [p for k, v in trees.items() if v and re.search(r"(^|/)\.claude/(rules|commands)$", k) for p in walk(root / k)
                 if p.suffix == ".md" and not _sensitive(p) and is_kind(p, stat.S_ISREG)]     # in the digest's order
    except OSError:                 # then the tree itself is UNREADABLE
        rules = []
    start = [p for f in (*(root / k for k, v in instr.items() if readable(v)), *(Path(k) for k, v in ufiles.items() if readable(v)), *rules)
             for p in dict.fromkeys((f, f.resolve()))]
    imports = _imports(root, start)
    stats = {name: _stat_meta(pth) for name, pth in (stat_surfaces or {}).items()}
    unobs = lambda vals: any(v in (SKIPPED, "skipped-outside-root", "depth-limit", "count-limit", "not-utf-8", "unresolvable root") for v in vals)
    memory = [v for k, v in ufiles.items() if Path(k).name == "MEMORY.md"]
    hooks = lambda p: bool(re.search(r"(^|/)\.claude/hooks(/|$)", p))
    rule = re.compile(r"(^|/)\.claude/(rules|commands)/")
    unread = SKIPPED in (*ufiles.values(), *instr.values()) or any(rule.search(p) for p in skipped + linked)      # what these import is not known
    surfaces = {"instruction-files": "partial" if unobs(instr.values()) or not known else "covered",
                "prompt-trees": "partial" if not known or "count-limit" in instr.values() or any(not hooks(s) for s in skipped + linked) else "covered",
                "hook-scripts": "partial" if "count-limit" in instr.values() or any(hooks(s) for s in skipped + linked) else "covered",
                "registries": "partial" if unobs(files.values()) else "covered",
                "user-files": ("partial" if unobs(ufiles.values()) or None in ufiles.values() else "covered") if ufiles else "not-observed",
                "imports": "partial" if unread or "count-limit" in instr.values() or unobs(imports.values()) else "covered",
                "memory-index": ("partial" if unobs(memory) or None in memory else "covered") if memory else "not-observed",
                "user-prompt-trees": "not-observed"}
    for s in ALWAYS_UNOBSERVED:
        surfaces[s] = "stat-only" if s in stats else "not-observed"
    skipped, linked = sorted(skipped), sorted(linked)
    combined = hashlib.sha256(json.dumps([files, trees, ufiles, instr, imports, stats, skipped], sort_keys=True).encode()).hexdigest()
    return {"schema": SCHEMA_CFG, "host": socket.gethostname(), "worktree": str(root),
            "commit": git(root, "rev-parse", "HEAD").strip(),
            "dirty": bool(git(root, "status", "--porcelain", unlisted=[]).strip()), "provider": provider,
            "files": files, "trees": trees, "user_files": ufiles, "instruction_files": instr,
            "imports": imports, "skipped_sensitive": skipped, "linked_directories": linked, "nested_repositories": nested, "stat_surfaces": stats, "stat_paths": dict(stat_surfaces or {}),
            "surfaces": surfaces, "generation": combined[:16], "timestamp": now()}


def cmd_config_snapshot(a: argparse.Namespace) -> int:
    stats = {}
    for item in a.stat_surface or []:
        name, sep, pth = item.partition("=")
        if not sep or name not in ALWAYS_UNOBSERVED or not pth:
            print(f"--stat-surface wants NAME=PATH with NAME in {list(ALWAYS_UNOBSERVED)}: {item!r}", file=sys.stderr)
            return EXIT_ERROR
        stats[name] = str(Path(pth).expanduser().absolute())       # `config check` may run from another directory
    root = toplevel(Path(a.repo or "."))
    if why := inside_tree(root, a.out):
        raise SystemExit(f"config snapshot: {why}")
    emit(config_identity(root, a.provider, a.user_file or [], stats), a.out)
    return EXIT_OK


def cmd_config_check(a: argparse.Namespace) -> int:
    """Compare a recorded identity with the checkout NOW and say WHICH surfaces the verdict covers.
    VERIFIED-CHANGED (3): something covered differs. UNKNOWN (6): a covered file was unreadable, so sameness
    cannot be shown. MISSING-REQUIRED-EVIDENCE (6): a surface named by --require is not covered. PARTIAL (11):
    nothing covered changed, but surfaces remain unobserved (the default outcome: settings and MCP are never
    read). VERIFIED-CURRENT-WITHIN-DECLARED-SCOPE (0): as PARTIAL, but the caller declared with
    --declared-scope-covered-only that the claim is limited to the covered surfaces. 4: other host. 2: malformed."""
    try:
        rec = json.loads(Path(a.file).read_text())
    except (OSError, ValueError) as exc:
        print(f"ERROR: unreadable: {exc}", file=sys.stderr)
        return EXIT_ERROR
    if not isinstance(rec, dict):
        print("ERROR: the record is not a JSON object", file=sys.stderr)
        return EXIT_ERROR
    missing = [k for k in ("worktree", "files", "trees", "user_files", "instruction_files", "imports", "stat_surfaces",
                           "surfaces", "generation") if k not in rec]
    types = {"files": dict, "trees": dict, "user_files": dict, "instruction_files": dict, "imports": dict,
             "stat_surfaces": dict, "stat_paths": dict, "surfaces": dict, "worktree": str, "generation": str, "provider": str}
    missing += [f"{k}(type)" for k, ty in types.items() if k in rec and not isinstance(rec[k], ty)]
    if re.fullmatch(r"icn-config-identity/[12]", str(rec.get("schema"))):
        print("ERROR: recorded by an earlier version of this tool, which looked in fewer places: take a new snapshot", file=sys.stderr)
        return EXIT_ERROR
    if rec.get("schema") != SCHEMA_CFG or missing:
        print(f"ERROR: wrong schema or missing fields {missing}", file=sys.stderr)
        return EXIT_ERROR
    if not _host_eq(rec.get("host", ""), socket.gethostname()):
        print("WRONG_HOST: recorded on a different host (name not echoed)")
        return EXIT_WRONG_HOST
    root = recorded_worktree(rec["worktree"])
    if root is None:
        print("ERROR: the recorded worktree is not an absolute path (an empty or relative path would be read as "
              "whatever checkout the caller stands in)", file=sys.stderr)
        return EXIT_ERROR
    if not root.is_dir():
        print("UNKNOWN: the recorded worktree no longer exists at that path (moved or removed); nothing about the configuration was verified")
        return EXIT_UNKNOWN
    if subprocess.run(["git", "-C", str(root), "rev-parse", "--git-dir"], capture_output=True, env=git_env()).returncode != 0:
        print("ERROR: the recorded worktree is no longer a git checkout", file=sys.stderr)
        return EXIT_ERROR
    sp = rec.get("stat_paths") or {}
    if not all(isinstance(k, str) and isinstance(v, str) and v and "\0" not in v and k in ALWAYS_UNOBSERVED for k, v in sp.items()) \
            or not all(isinstance(k, str) for k in rec["user_files"]):
        print("ERROR: stat_paths / user_files hold values of the wrong type", file=sys.stderr)
        return EXIT_ERROR
    stat_paths = dict(sp)
    cur = config_identity(root, rec.get("provider", "?"), list(rec["user_files"]), stat_paths)
    unreadable = []
    changed = []
    # a prompt tree below a link is found on the walk that looks for instruction files there: if that was cut short, a missing tree shows nothing
    short_n, short_w = (any(v in LIMITS or k.endswith("cannot be listed)") for k, v in d["instruction_files"].items()) for d in (cur, rec))
    def cmp(label, now_d, was_d):
        cut_n, cut_w = (any(v in LIMITS for v in d.values()) for d in (now_d, was_d))
        for k in sorted(set(now_d) | set(was_d)):
            n, w = now_d.get(k), was_d.get(k)
            # with a directory unlisted on one side, a file missing there may only be out of sight
            if UNREADABLE in (n, w) or (n is None and UNLISTED_KEY in now_d) or (w is None and UNLISTED_KEY in was_d) \
                    or (label == "tree" and k not in CFG_TREES and n != w and ((n is None and short_n) or (w is None and short_w))) \
                    or (n != w and (n in LIMITS or w in LIMITS or (n is None and cut_n) or (w is None and cut_w))):
                unreadable.append(f"{label} {k}")
            elif n != w:
                changed.append(f"{label} {k}")
    cmp("file", cur["files"], rec["files"]); cmp("tree", cur["trees"], rec["trees"])
    cmp("user file", cur["user_files"], rec["user_files"]); cmp("instruction file", cur["instruction_files"], rec["instruction_files"])
    cmp("import", cur["imports"], rec["imports"])
    changed += [f"surface {k} (stat)" for k in sorted(set(cur["stat_surfaces"]) | set(rec["stat_surfaces"]))
                if cur["stat_surfaces"].get(k) != rec["stat_surfaces"].get(k)]
    if changed:
        print("VERIFIED-CHANGED: " + "; ".join(changed) + " -> a session started now loads different configuration than "
              "the recorded one; a session already running keeps what it loaded (restart to adopt)")
        return EXIT_STALE
    if unreadable:
        print("UNKNOWN: unreadable, or beyond the number of entries looked at, now or when recorded, so sameness cannot be shown: " + "; ".join(unreadable))
        return EXIT_UNKNOWN
    if cur["generation"] != rec["generation"]:
        print("VERIFIED-CHANGED: the recorded generation differs from the current one although no single item was "
              "identified (a surface was added or removed)")
        return EXIT_STALE
    cur_s = cur["surfaces"]
    uncovered = sorted(k for k, v in cur_s.items() if v != "covered")
    need = [s for s in (a.require or []) if cur_s.get(s) != "covered"]
    if need:
        print(f"MISSING-REQUIRED-EVIDENCE: required surface(s) {need} are not covered ({', '.join(f'{k}={cur_s[k]}' for k in need if k in cur_s) or 'unknown surface name'})")
        return EXIT_UNKNOWN
    dirty = " (checkout has uncommitted changes, so the identity covers working-tree content)" if cur["dirty"] else ""
    covered = sorted(k for k, v in cur_s.items() if v == "covered")
    if uncovered and not a.declared_scope_covered_only:
        print(f"PARTIAL: nothing covered has changed since generation {rec['generation']}, but this says NOTHING about: "
              + ", ".join(f"{k} ({cur_s[k]})" for k in uncovered) + f". Covered: {', '.join(covered)}.{dirty}")
        return EXIT_PARTIAL
    print(f"VERIFIED-CURRENT-WITHIN-DECLARED-SCOPE: generation {rec['generation']} still describes the covered surfaces "
          f"({', '.join(covered)}); not covered: {', '.join(uncovered) or 'none'}.{dirty}")
    return EXIT_OK


# ----------------------------------------------------------------------------- seal

def seal_files(d: Path, manifest_rel: str) -> list[str]:
    """Raises OSError when a directory cannot be listed or a file cannot be looked at: a seal must not miss anything."""
    out = []
    for p in walk(d):
        rel = p.relative_to(d).as_posix()
        if rel == manifest_rel:
            continue
        if p.is_symlink():
            out.append(rel)            # listed so verify can refuse it
        elif is_kind(p, stat.S_ISREG):
            out.append(rel)
        elif not is_kind(p, stat.S_ISDIR):
            raise OSError(0, "neither a file nor a directory", str(p))
    return out


def cmd_seal_create(a: argparse.Namespace) -> int:
    d = Path(a.dir).resolve()
    if "/" in a.manifest or a.manifest in ("", ".", ".."):
        print("REFUSED: --manifest must be a plain file name inside the sealed directory")
        return EXIT_SEAL
    mp = d / a.manifest
    if mp.is_symlink() or (mp.exists() and not (mp.is_file() and re.match(rb"# files=\d", mp.read_bytes()))):
        print(f"REFUSED: {a.manifest} exists and is not a seal manifest; it would be overwritten")
        return EXIT_SEAL
    try:
        names = seal_files(d, a.manifest)
        if not names:
            print(f"REFUSED: {d} holds no files, so there is nothing to seal")
            return EXIT_SEAL
        if any((d / n).is_symlink() for n in names):
            print("REFUSED: the directory contains symlinks; a seal over links proves nothing about their targets")
            return EXIT_SEAL
        if odd := [n for n in names if n.splitlines() != [n] or n != n.encode(errors="replace").decode()]:
            print(f"REFUSED: a file name with a line break or bytes that are not UTF-8 cannot be listed in a seal: {odd[0]!r}")
            return EXIT_SEAL
        lines = [f"{hashlib.sha256((d / n).read_bytes()).hexdigest()}  {n}" for n in names]
    except OSError as exc:
        print(f"REFUSED: {exc.filename} cannot be read, so the seal would not cover it")
        return EXIT_SEAL
    (d / a.manifest).write_text(f"# files={len(lines)}\n" + "".join(ln + "\n" for ln in lines))
    print(f"SEALED: files={len(lines)} manifest={a.manifest}")
    return EXIT_OK


def cmd_seal_verify(a: argparse.Namespace) -> int:
    rc, msg, _ = _seal_state(Path(a.dir).resolve(), a.manifest)
    print(msg)
    return rc


# ----------------------------------------------------------------------------- main

def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)

    fr = sub.add_parser("frame").add_subparsers(dest="sub", required=True)
    s = fr.add_parser("snapshot")
    s.add_argument("--repo")
    s.add_argument("--out")
    s.add_argument("--campaign")
    s.add_argument("--objective")
    s.add_argument("--next-action")
    s.add_argument("--authorization")
    s.add_argument("--authorization-file")
    s.set_defaults(fn=cmd_frame_snapshot)
    c = fr.add_parser("check")
    c.add_argument("file")
    c.add_argument("--max-age", type=int, default=6 * 3600)
    c.set_defaults(fn=cmd_frame_check)

    rc = sub.add_parser("record").add_subparsers(dest="sub", required=True)
    r = rc.add_parser("run")
    r.add_argument("--task", required=True)
    r.add_argument("--out", required=True)
    r.add_argument("--cwd")
    r.add_argument("--expect-marker", action="append",
                   help="regex the output must contain, proving the intended code path ran (repeatable)")
    r.add_argument("--runs-no-tests", action="store_true",
                   help="declare that the command runs no tests although it mentions one (`cargo clippy --features test`); the record says so")
    r.add_argument("command", nargs=argparse.REMAINDER)
    r.set_defaults(fn=cmd_record_run)
    k = rc.add_parser("check")
    k.add_argument("file")
    k.add_argument("--expect-digest", metavar="SHA256",
                   help="the record file's sha256 as retained somewhere the record's editor cannot reach (assurance 3)")
    k.add_argument("--sealed-by", metavar="DIR",
                   help="a sealed evidence directory that must contain this record (assurance 3); name the manifest with --manifest")
    k.add_argument("--manifest", default="SEAL.sha256", help="plain file name of the seal manifest inside --sealed-by")
    k.add_argument("--require-assurance", type=int, choices=(2, 3), metavar="N",
                   help="exit 6 (MISSING-REQUIRED-EVIDENCE) unless at least this assurance level was reached")
    k.set_defaults(fn=cmd_record_check)

    ci = sub.add_parser("ci-classify")
    ci.add_argument("file", help="JSON file, or - for stdin")
    ci.set_defaults(fn=cmd_ci_classify)

    sc = sub.add_parser("scope")
    sc.add_argument("--repo")
    sc.add_argument("--allow", action="append", required=True, help="paths this task may change, with *, ** and ? as wildcards (repeatable); [ and { stand for themselves")
    sc.set_defaults(fn=cmd_scope)

    ow = sub.add_parser("ownership")
    ow.add_argument("file", help='JSON: {"tasks":[{"id","agent","worktree","paths":[...],"cargo_target"}]}')
    ow.set_defaults(fn=cmd_ownership)

    rv = sub.add_parser("review").add_subparsers(dest="sub", required=True)
    b = rv.add_parser("bind")
    b.add_argument("--repo")
    b.add_argument("--out", required=True)
    b.add_argument("--reviewer", required=True)
    b.add_argument("--author")
    b.add_argument("--scope")
    b.add_argument("--findings", nargs="*")
    b.set_defaults(fn=cmd_review_bind)
    k2 = rv.add_parser("check")
    k2.add_argument("file")
    k2.set_defaults(fn=cmd_review_check)

    ss = sub.add_parser("session-state")
    ss.add_argument("file")
    ss.set_defaults(fn=cmd_session_state)

    lc = sub.add_parser("lifecycle")
    lc.add_argument("file")
    lc.set_defaults(fn=cmd_lifecycle)

    idn = sub.add_parser("identity").add_subparsers(dest="sub", required=True)
    s1 = idn.add_parser("snapshot")
    s1.add_argument("--repo")
    s1.add_argument("--out")
    for f in ("session", "scope", "owner", "evidence", "state"):
        s1.add_argument(f"--{f}", required=True)
    s1.set_defaults(fn=cmd_identity_snapshot)
    s2 = idn.add_parser("check")
    s2.add_argument("file")
    s2.set_defaults(fn=cmd_identity_check)

    cf = sub.add_parser("config").add_subparsers(dest="sub", required=True)
    c1 = cf.add_parser("snapshot")
    c1.add_argument("--repo")
    c1.add_argument("--out")
    c1.add_argument("--provider", required=True)
    c1.add_argument("--user-file", action="append")
    c1.add_argument("--stat-surface", action="append", metavar="NAME=PATH",
                    help="opt in to os.stat-only coverage of settings|mcp|hook-wiring (the file is never opened)")
    c1.set_defaults(fn=cmd_config_snapshot)
    c2 = cf.add_parser("check")
    c2.add_argument("file")
    c2.add_argument("--require", action="append", metavar="SURFACE",
                    help="a surface that MUST be covered; otherwise MISSING-REQUIRED-EVIDENCE (rc 6)")
    c2.add_argument("--declared-scope-covered-only", action="store_true",
                    help="the caller states its claim is limited to the covered surfaces: PARTIAL becomes rc 0 with that scope named")
    c2.set_defaults(fn=cmd_config_check)

    sl = sub.add_parser("seal").add_subparsers(dest="sub", required=True)
    for nm, fn in (("create", cmd_seal_create), ("verify", cmd_seal_verify)):
        x = sl.add_parser(nm)
        x.add_argument("dir")
        x.add_argument("--manifest", default="SEAL.sha256")
        x.set_defaults(fn=fn)

    a = ap.parse_args(argv)
    if getattr(a, "command", None) and a.command and a.command[0] == "--":
        a.command = a.command[1:]
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(errors="backslashreplace")       # a file name need not be text
    try:
        return a.fn(a)
    except SystemExit as exc:
        if not isinstance(exc.code, str):
            raise
        print(exc.code, file=sys.stderr)
    except (OSError, RuntimeError, ValueError) as exc:
        print(f"ERROR: {type(exc).__name__}: {exc}", file=sys.stderr)
    return EXIT_ERROR


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
