#!/usr/bin/env python3
"""Tests for scripts/icn-session-metrics.py on a synthetic transcript. Run: python3 -I scripts/tests/test_icn_session_metrics.py"""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

TOOL = Path(__file__).resolve().parents[1] / "icn-session-metrics.py"
fails = 0


def check(name, cond, detail=""):
    global fails
    print(("  ok   " if cond else "  FAIL ") + name + ("" if cond else f"\n         {str(detail)[:500]}"))
    fails += 0 if cond else 1


def T(sec):
    return f"2026-12-18T10:00:{sec:02d}+00:00"


def use(i, name, inp, sec, **kw):
    return {"type": "assistant", "timestamp": T(sec), "message": {"usage": {"input_tokens": 5, "cache_creation_input_tokens": 100, "cache_read_input_tokens": 1000},
            "content": [{"type": "tool_use", "id": i, "name": name, "input": inp}]}, **kw}


def res(i, body, sec, err=False):
    return {"type": "user", "timestamp": T(sec), "message": {"content": [{"type": "tool_result", "tool_use_id": i, "content": body, "is_error": err}]}}


def prompt(txt, sec):
    return {"type": "user", "timestamp": T(sec), "message": {"content": txt}}


def run(events, *extra, raw=None):
    with tempfile.TemporaryDirectory() as td:
        p = Path(td) / "t.jsonl"
        p.write_text(raw if raw is not None else "\n".join(json.dumps(e) for e in events) + "\n")
        r = subprocess.run([sys.executable, "-I", str(TOOL), str(p), "--json", str(Path(td) / "o.json"), *extra], capture_output=True, text=True)
        o = json.loads((Path(td) / "o.json").read_text()) if (Path(td) / "o.json").exists() else None
        return r.returncode, r.stdout + r.stderr, (o[0] if isinstance(o, list) else o)


PROMPT_MARK = "PROMPT-TEXT-MARKER"
ev = [prompt(PROMPT_MARK, 0), use("a", "Skill", {"skill": "x"}, 2), use("b", "Read", {"file_path": "/x/f.py"}, 10), res("b", "ok", 11),
      use("c", "Read", {"file_path": "/x/f.py"}, 12), res("c", "ok", 13),
      use("d", "Edit", {"file_path": "/x/f.py", "old_string": "a", "new_string": "b"}, 20), res("d", "ok", 21),
      use("e", "Edit", {"file_path": "/x/f.py", "old_string": "b", "new_string": "c"}, 22), res("e", "ok", 23),
      use("f", "Edit", {"file_path": "/x/f.py", "old_string": "c", "new_string": "d"}, 24), res("f", "ok", 25),
      use("g", "Bash", {"command": "python3 -I scripts/tests/test_x.py"}, 30), res("g", "waiting: another build is running", 38),
      use("h", "Bash", {"command": "git push"}, 40), res("h", "Permission to use Bash has been denied", 41, err=True),
      prompt("stop that", 50),
      use("z", "Bash", {"command": "ls"}, 51, isSidechain=True), res("z", "x", 52)]
rc, out, o = run(ev, "--completed", "partial")
check("a synthetic transcript is read", rc == 0 and o is not None, out)
check("initial context = input + cache creation + cache read of the first main message", o["initial_context_tokens"] == 1105, o)
check("time to first action skips bookkeeping (Skill at 2s) and counts the first Read at 10s", o["t_first_action_s"] == 10.0, o["t_first_action_s"])
check("time to first mutation is the first Edit", o["t_first_mutation_s"] == 20.0, o["t_first_mutation_s"])
check("a second Read of an unedited path is one redundant read", o["redundant_reads"] == 1, o["redundant_reads"])
check("three edits of one file make one rework file", o["rework_files"] == 1, o["rework_files"])
check("verification wall time is the 8 seconds of the test command", o["verification_time_s"] == 8.0, o["verification_time_s"])
check("a build-lock message is one contention event", o["build_contention_events"] == 1, o["build_contention_events"])
check("a policy refusal is one permission refusal", o["permission_refusals"] == 1, o["permission_refusals"])
check("one typed message after the first prompt is one interruption", o["operator_interruptions"] == 1, o["operator_interruptions"])
check("a sidechain call is delegated, not a main-thread call", o["delegated_tool_calls"] == 1 and o["tool_calls"] == 8, (o["delegated_tool_calls"], o["tool_calls"]))
check("scope violations are null, never zero; completion is what the operator said", o["scope_violations"] is None and o["objective_completion"] == "partial")
check("the output carries no prompt text and no path", PROMPT_MARK not in json.dumps(o) and "/x/f.py" not in json.dumps(o), o)

def row(txt, sec, **kw):
    return {**prompt(txt, sec), **kw}


ev3 = [row("continued from before", 0, isCompactSummary=True), row("do it", 5, origin={"kind": "human"}), use("a", "Bash", {"command": "ls"}, 9), res("a", "x", 10),
       row("<task-notification>done</task-notification>", 20, origin={"kind": "task-notification"}), row("<task-notification>old form</task-notification>", 21),
       row("<command-name>/export</command-name>", 22), row("<local-command-stdout>ok</local-command-stdout>", 23), row("summary", 24, isCompactSummary=True),
       row("[Request interrupted by user]", 25), row("and also this", 30, origin={"kind": "human"}), row("no origin recorded", 31)]
rc, out, o = run(ev3)
check("only what the operator typed is an interruption: not notifications, summaries, slash commands or their output", o["operator_interruptions"] == 2, o["operator_interruptions"])
check("...and the clock starts at the first typed message, not at a summary", o["t_first_action_s"] == 4.0, o["t_first_action_s"])

acts = [use("a", "Edit", {"file_path": "/x/f.py", "old_string": "a", "new_string": "b"}, 9), row("also this", 30, origin={"kind": "human"}),
        use("b", "Edit", {"file_path": "/x/g.py", "old_string": "a", "new_string": "b"}, 40)]
for form in ("<command-name>/icn-preflight</command-name>", "<command-message>icn-preflight</command-message>\n<command-name>/icn-preflight</command-name>"):
    rc, out, o = run([row(form, 0), row("skill text", 0, isMeta=True), *acts])
    check("a session opened with a slash command starts there, and the next typed message is an interruption",
          (o["t_first_action_s"], o["t_first_mutation_s"], o["operator_interruptions"]) == (9.0, 9.0, 1), o)
rc, out, o = run([row("<command-name>/export</command-name>", 0), row("<local-command-stdout>ok</local-command-stdout>", 1), row("do it", 5), *acts])
check("a local command before the first prompt does not start the clock, and that prompt is no interruption",
      (o["t_first_action_s"], o["operator_interruptions"]) == (4.0, 1), o)

rc, out, o = run([{**e, "isSidechain": True} for e in ev])
check("a sub-agent's own file has no main thread: its main-thread numbers are null with a reason, never zero",
      rc == 0 and o["tool_calls"] is None and o["operator_interruptions"] is None and o["rework_files"] is None and o["delegated_tool_calls"] == 9
      and "main_thread" in o["unavailable"], o)
rc, out, o = run(None, raw="\n".join(json.dumps(e) for e in ev) + '\n{"type":"assistant","mess')
check("lines that cannot be read are counted and named in the output", rc == 0 and o["unreadable_lines"] == 1 and "unreadable_lines=1" in out, (out, o))
check("...and a whole file says 0", run(ev)[2]["unreadable_lines"] == 0)

ev2 = [{k: v for k, v in e.items() if k != "timestamp"} for e in ev]
rc, out, o = run(ev2)
check("with no timestamps the time metrics are null with a stated reason, not zero",
      o["t_first_action_s"] is None and o["verification_time_s"] is None and "timing" in o["unavailable"] and "objective_completion" in o["unavailable"], o)

rc, out, o = run(None, raw="not json at all\n")
check("unreadable input exits 2 with a message", rc == 2 and "Traceback" not in out, (rc, out))
rc, out, o = run(None, raw='{"type":"assistant","message":null}\n{"type":"user","message":"x"}\n[1]\n')
check("hostile shapes never produce a traceback", "Traceback" not in out, out)
rc, out, o = run(None, raw="[" * 200000 + "\n")
check("deeply nested input exits 2 with a message", rc == 2 and "Traceback" not in out, (rc, out[-200:]))

# evidence: --json never replaces a file, above all not a transcript
with tempfile.TemporaryDirectory() as td:
    td = Path(td)
    A, B, link = td / "a.jsonl", td / "b.jsonl", td / "link"
    for x in (A, B):
        x.write_text("\n".join(json.dumps(e) for e in ev) + "\n")
    link.symlink_to(td / "nowhere")
    call = lambda *x: subprocess.run([sys.executable, "-I", str(TOOL), *map(str, x)], capture_output=True, text=True)
    before = A.read_bytes()
    for what, args in (("the transcript itself", (A, "--json", A)), ("another transcript, as a shell glob does", ("--json", A, B)), ("a link", (B, "--json", link))):
        r = call(*args)
        check(f"--json refuses {what} and changes nothing", r.returncode == 2 and A.read_bytes() == before and not (td / "nowhere").exists(), (r.returncode, r.stderr))
    r = call(A, "--json", td / "no/such/o.json")
    check("--json into a missing directory is a message, not a traceback", r.returncode == 2 and "Traceback" not in r.stderr, r.stderr)
    r = call(A, "--json", td / "o.json")
    check("the written file is private to its owner", r.returncode == 0 and (td / "o.json").stat().st_mode & 0o077 == 0)
    named = td / "0f0e-sess.jsonl"
    named.write_text("\n".join(json.dumps({**e, "sessionId": "0f0e-sess"}) for e in ev) + "\n")
    r = call(named)
    check("a session id is not printed through the file name", r.returncode == 0 and "0f0e-sess" not in r.stdout, r.stdout)
    other = td / "11111111-2222-3333-4444-555555555555.jsonl"
    other.write_bytes(named.read_bytes())
    r = call(other)
    check("...nor when the file is named after another session than its rows", r.returncode == 0 and "11111111-2222" not in r.stdout, r.stdout)
    odd = os.fsencode(td) + b"/odd-\xff.jsonl"
    with open(odd, "wb") as f:
        f.write(before)
    r = subprocess.run([sys.executable, "-I", str(TOOL), odd], capture_output=True, text=True)
    check("a file name that is not valid text costs no traceback", r.returncode == 0 and "odd-" in r.stdout and "Traceback" not in r.stderr, r.stderr[-300:])
    r = call(td / "gone.jsonl")
    check("an error names the file, not its folder", r.returncode == 2 and "gone.jsonl" in r.stderr and str(td) not in r.stderr, r.stderr)
    os.mkfifo(td / "pipe")
    check("a pipe is refused instead of waited for", call(td / "pipe").returncode == 2)

for what, events in (("no result", [e for e in ev if e is not ev[13]]), ("no time on its result", [{k: v for k, v in e.items() if k != "timestamp"} if e is ev[13] else e for e in ev])):
    rc, out, o = run(events)
    check(f"a check with {what} makes the verification time null with a reason, not zero", o["verification_time_s"] is None and "verification_time_s" in o["unavailable"], o)
blank = {**use("s", "ToolSearch", {}, 1), "message": {"model": "<synthetic>", "usage": {"input_tokens": 0}, "content": []}}
nothing = {**blank, "message": {"usage": {"output_tokens": 3}, "content": []}}
check("a synthetic message or one without input counts does not make the context 0", run([ev[0], blank, nothing, *ev[1:]])[2]["initial_context_tokens"] == 1105)
rc, out, o = run([prompt("a\u2028b\x85c", 0), *ev[1:]], raw="\n".join(json.dumps(e, ensure_ascii=False) for e in [prompt("a\u2028b\x85c", 0), *ev[1:]]))
check("a line separator inside a JSON string does not split the row", o["unreadable_lines"] == 0 and o["t_first_action_s"] == 10.0, o)

print("ALL SESSION-METRICS TESTS PASSED" if not fails else f"{fails} FAILURE(S)")
sys.exit(1 if fails else 0)
