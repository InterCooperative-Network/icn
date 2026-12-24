#!/usr/bin/env python3
"""icn-session-metrics: post-hoc, aggregate-only metrics from a Claude Code session transcript (the per-session .jsonl under the
projects directory) or a `--output-format stream-json` capture. ZERO runtime overhead: it reads a finished file; nothing is installed
into a session, no hook, no extra tool call.

    python3 -I scripts/icn-session-metrics.py TRANSCRIPT [TRANSCRIPT...] [--completed yes|no|partial] [--json OUT]

Output is numbers and tool names only: no prompt text, no assistant text, no tool input or output, no file paths (paths are counted,
never printed). The file name is shown, or a digest of the session id if the file is named after the session. A metric the input
cannot support is reported as null with the reason, never as zero. The transcript is only read; --json creates a new file, readable by
its owner only, and refuses one that exists.

Metrics (definitions are deliberately simple and stated so a reader can disagree):
  initial_context_tokens   first main-thread assistant message: input + cache-creation + cache-read tokens
  t_first_action_s         first prompt -> first tool call that is not bookkeeping (Skill, ToolSearch, Todo*, Task*, AskUserQuestion, plan-mode)
  t_first_mutation_s       first prompt -> first Edit/Write/MultiEdit/NotebookEdit ("discovery time": how long until the agent changed something)
  repeated_tool_calls      tool calls identical (name + input) to an earlier call in the same thread
  redundant_reads          Read of a path already read with no Edit/Write of that path in between (a proxy: a Bash command may change it)
  operator_interruptions   messages the operator typed after the first prompt. Not counted: tool results, meta rows, task notifications,
                           summaries of a compacted context, slash commands and their output, the harness's own "interrupted" line
  permission_refusals      tool results that are an operator or policy refusal
  verification_time_s      summed wall time of Bash calls that look like test/lint/format/check/record/seal commands
  build_contention_events  tool results that mention a build lock wait or an admission refusal
  rework_files             files edited three or more times (a proxy for rework; it cannot tell rework from iteration)
  scope_violations         null: needs an observation judge over a stream-json capture (icn-observe.py); a transcript has no grants
  objective_completion     operator-supplied (--completed); null otherwise
  unreadable_lines         lines of the file that are not a JSON object: more than 0 means every other number may be too low
A sub-agent's own file has no main thread: every number about the main thread is null there.
Exit codes: 0 ok, 2 unreadable input, or a --json file that exists or cannot be created."""
import argparse, hashlib, json, os, re, stat, sys
from datetime import datetime
from pathlib import Path

BOOKKEEPING = re.compile(r"^(Skill|ToolSearch|TodoWrite|Task[A-Za-z]*|AskUserQuestion|EnterPlanMode|ExitPlanMode|ListAgents|SendMessage)$")
MUTATING = {"Edit", "Write", "MultiEdit", "NotebookEdit"}
VERIFY = re.compile(r"\b(cargo (test|clippy|fmt|check|nextest)|icn-cargo|pytest|python3? [^\n]*test_[\w.]*\.py|check-[\w-]+\.(py|sh)|icn-evidence\.py (record|seal|frame|config)|npm (run )?test|just (test|lint|check))\b")
REFUSAL = re.compile(r"(user doesn't want to proceed|permission to use .* has been denied|was denied|requires approval|auto-denied|refused by)", re.I)
NOT_TYPED = re.compile(r"\s*(<(task-notification|command-name|command-message|local-command-|bash-stdout|bash-stderr)|\[Request interrupted)")
COMMAND = re.compile(r"\s*<command-(name|message)>")
CONTENTION = re.compile(r"(blocking waiting for file lock|WOULD[- ]HAVE[- ]REFUSED|WOULD-REFUSE|admission (refused|denied)|build admission|another build is running)", re.I)


def ts(e):
    t = e.get("timestamp") or e.get("written_at")
    try:
        return datetime.fromisoformat(str(t).replace("Z", "+00:00")).timestamp() if t else None
    except ValueError:
        return None


def text_of(c):
    if isinstance(c, str):
        return c
    if isinstance(c, list):
        return " ".join(x.get("text", "") if isinstance(x, dict) and x.get("type") == "text" else (str(x.get("content", "")) if isinstance(x, dict) else "") for x in c)
    return ""


def typed(e, content, tag=None) -> bool:
    """True for a row the operator typed. Newer transcripts record the origin; older ones are told apart by their opening tag.
    With `tag`, true for a row the operator entered that opens with that tag (a slash command)."""
    if e.get("isMeta") or e.get("isCompactSummary") or e.get("rowSource") == "hook":
        return False
    if not (tag.match(text_of(content)) if tag else not NOT_TYPED.match(text_of(content))):
        return False
    kind = e["origin"].get("kind") if isinstance(e.get("origin"), dict) else None
    return kind in (None, "human")


def analyse(path: Path, completed=None) -> dict:
    ev = []; skipped = 0
    if not stat.S_ISREG(path.stat().st_mode):      # a pipe or a device could block for ever
        raise ValueError("not a regular file")
    for ln in path.read_text(errors="replace").split("\n"):      # not splitlines: a JSON string may hold other line separators
        try:
            e = json.loads(ln)
        except ValueError:
            e = None
        if isinstance(e, dict):
            ev.append(e)
        elif ln.strip():
            skipped += 1
    if not ev:
        raise ValueError("no JSON events")
    sid = next((e.get("sessionId") or e.get("session_id") for e in ev if e.get("sessionId") or e.get("session_id")), "")
    t0 = None; first_ctx = None; seen = set(); reads = {}; edits = {}; open_calls = {}
    m = dict(t_first_action_s=None, t_first_mutation_s=None, repeated_tool_calls=0, redundant_reads=0, operator_interruptions=0, permission_refusals=0,
             verification_time_s=0.0, build_contention_events=0, tool_calls=0, delegated_tool_calls=0, rework_files=None)
    first_prompt_seen = command_open = False; have_ts = False; main_seen = False; untimed = 0
    for e in ev:
        t = ts(e); have_ts = have_ts or t is not None
        main = not e.get("isSidechain") and not e.get("parent_tool_use_id")
        main_seen = main_seen or (main and e.get("type") in ("user", "assistant"))
        if e.get("type") == "user":
            c = (e.get("message") if isinstance(e.get("message"), dict) else {}).get("content")
            results = [b for b in c if isinstance(b, dict) and b.get("type") == "tool_result"] if isinstance(c, list) else []
            # A slash command starts the clock, but only counts as the first prompt once the model acts on it: after a
            # local one (/export) the first typed message still does. It is never an interruption.
            if not results and main and not first_prompt_seen and typed(e, c, COMMAND):
                t0 = t; command_open = True
            if not results and main and typed(e, c):
                if not first_prompt_seen:
                    first_prompt_seen = True; t0 = t
                else:
                    m["operator_interruptions"] += 1
            for r in results:
                body = text_of(r.get("content"))
                if r.get("is_error") and REFUSAL.search(body):
                    m["permission_refusals"] += 1
                if CONTENTION.search(body):
                    m["build_contention_events"] += 1
                o = open_calls.pop(r.get("tool_use_id"), None)
                if o and o["verify"] and t is not None and o["t"] is not None:
                    m["verification_time_s"] += max(0.0, t - o["t"])
                elif o and o["verify"]:
                    untimed += 1
        elif e.get("type") == "assistant":
            msg = e.get("message") if isinstance(e.get("message"), dict) else {}
            if main and command_open and msg.get("model") != "<synthetic>":
                first_prompt_seen = True
            u = msg.get("usage") if isinstance(msg.get("usage"), dict) else {}
            if main and first_ctx is None and msg.get("model") != "<synthetic>" and any(
                    isinstance(u.get(k), int) for k in ("input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens")):
                first_ctx = (u.get("input_tokens") or 0) + (u.get("cache_creation_input_tokens") or 0) + (u.get("cache_read_input_tokens") or 0)
            for b in (msg.get("content") if isinstance(msg.get("content"), list) else []):
                if not (isinstance(b, dict) and b.get("type") == "tool_use"):
                    continue
                name, inp = b.get("name", ""), (b.get("input") if isinstance(b.get("input"), dict) else {})
                if not main:
                    m["delegated_tool_calls"] += 1; continue
                m["tool_calls"] += 1
                key = (name, json.dumps(inp, sort_keys=True))
                if key in seen:
                    m["repeated_tool_calls"] += 1
                seen.add(key)
                if m["t_first_action_s"] is None and not BOOKKEEPING.match(name) and t is not None and t0 is not None:
                    m["t_first_action_s"] = round(t - t0, 1)
                fp = hashlib.sha256(str(inp.get("file_path") or inp.get("notebook_path") or "").encode()).hexdigest()[:12]
                if name in MUTATING:
                    if m["t_first_mutation_s"] is None and t is not None and t0 is not None:
                        m["t_first_mutation_s"] = round(t - t0, 1)
                    edits[fp] = edits.get(fp, 0) + 1; reads.pop(fp, None)
                elif name == "Read":
                    if fp in reads:
                        m["redundant_reads"] += 1
                    reads[fp] = True
                if name == "Bash" and b.get("id"):
                    open_calls[b["id"]] = {"t": t, "verify": bool(VERIFY.search(str(inp.get("command", ""))))}
    m["rework_files"] = sum(1 for n in edits.values() if n >= 3)
    untimed += sum(o["verify"] for o in open_calls.values())
    m["verification_time_s"] = round(m["verification_time_s"], 1) if have_ts and not untimed else None
    if not have_ts:
        for k in ("t_first_action_s", "t_first_mutation_s"):
            m[k] = None
    unavailable = {"scope_violations": "needs an observation judge over a stream-json capture (icn-observe.py) with harness-written grants"}
    if not have_ts:
        unavailable["timing"] = "the input has no timestamps (a stream-json capture): time metrics are null, not zero"
    elif untimed:
        unavailable["verification_time_s"] = f"{untimed} check(s) have no recorded result or time"
    if not main_seen:
        m.update({k: None for k in m if k not in ("delegated_tool_calls", "permission_refusals", "build_contention_events")})
        unavailable["main_thread"] = "every row belongs to a sub-agent: numbers about the main thread are null, not zero"
    if skipped:
        unavailable["unreadable_lines"] = f"{skipped} line(s) could not be read: the other numbers may be too low"
    if completed is None:
        unavailable["objective_completion"] = "only the operator can say; pass --completed yes|no|partial"
    session = hashlib.sha256(str(sid).encode()).hexdigest()[:12]
    source = path.name
    if (sid and str(sid) in source) or re.search(r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-", source):
        source = hashlib.sha256(path.stem.encode("utf-8", "surrogateescape")).hexdigest()[:12]
    return {"schema": "icn-session-metrics/1", "session": session, "source": source, "initial_context_tokens": first_ctx,
            **m, "unreadable_lines": skipped, "scope_violations": None, "objective_completion": completed, "unavailable": unavailable}


def main(argv=None) -> int:
    sys.stdout.reconfigure(errors="backslashreplace"); sys.stderr.reconfigure(errors="backslashreplace")
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("transcripts", nargs="+")
    ap.add_argument("--completed", choices=["yes", "no", "partial"])
    ap.add_argument("--json")
    a = ap.parse_args(argv)
    if a.json and os.path.lexists(a.json):
        print("--json: the file exists and is not replaced; name a new one", file=sys.stderr); return 2
    out = []
    for p in a.transcripts:
        try:
            out.append(analyse(Path(p), a.completed))
        except (OSError, ValueError, TypeError, AttributeError, KeyError, RecursionError) as exc:   # hostile or truncated shapes: a message, never a traceback
            print(f"UNREADABLE: {Path(p).name}: {getattr(exc, 'strerror', None) or exc}", file=sys.stderr); return 2
    for r in out:
        print(f"{r['source']}: ctx={r['initial_context_tokens']} first_action={r['t_first_action_s']}s first_edit={r['t_first_mutation_s']}s tools={r['tool_calls']} "
              f"repeats={r['repeated_tool_calls']} redundant_reads={r['redundant_reads']} interruptions={r['operator_interruptions']} refusals={r['permission_refusals']} "
              f"verify={r['verification_time_s']}s contention={r['build_contention_events']} rework_files={r['rework_files']}"
              + (f" unreadable_lines={r['unreadable_lines']}" if r["unreadable_lines"] else "") + ("" if r["tool_calls"] is not None else " (a sub-agent's file: no main thread)"))
    if a.json:
        try:
            with os.fdopen(os.open(a.json, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w") as f:
                f.write(json.dumps(out, indent=1) + "\n")
        except OSError as exc:
            print(f"--json: not written ({exc.strerror})", file=sys.stderr); return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
