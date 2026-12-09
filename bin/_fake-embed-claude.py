#!/usr/bin/env python3
"""A stand-in for claude as a hosted session runs it, for the
marspot-embed tests.  No real agent runs on a test machine.

It takes the flags a host launches claude with: `--session-id <uuid>` or
`--resume <uuid>`, then anything else, all logged.  It registers as a
Claude Code session does (a record in $CLAUDE_CONFIG_DIR/sessions with
its inbox socket) and keeps its transcript where claude does
($CLAUDE_CONFIG_DIR/projects/<cwd, every non-alphanumeric made ->/
<uuid>.jsonl).  Each message that arrives on the inbox is one turn: a
user record, a while at work, then the assistant's answer and the
record claude writes when a turn ends.  Messages wait their turn.  The
user record of a message carries its frame's `msg_id` as
`origin.msg_id`, in the shape Claude Code 2.1.340 was seen to write
on 2026-12-09 for a frame from an embed host: a `type: user` record
with `isMeta: true`, `promptSource: system`, `turnOrigin: peer` and a
top-level `origin` {kind: peer, from: <the frame's from>, msg_id: <the
frame's msg_id>}, for a message that starts a turn and for one sent
mid-turn alike.

Started with `-- <prompt>`, the prompt is its first turn.  A turn whose
text says "Read the task in <file> and write your result to <file>."
writes `result of: ` and the task's text to the second file before the
turn ends, as a helper's agent does.

A message holding FAKE-APPROVE ends in a tool call no result follows,
as claude does while it waits for an approval, and the turn stays open.

A message holding `FAKE-HOOK <name>` runs the PreToolUse hooks for
SendMessage of the `--settings` file it was given, as claude runs them
before a SendMessage to <name>, and logs what they print
(`hook<TAB>pid<TAB>...`).  `FAKE-CTL-SEND <name>` and `FAKE-CTL-LIST`
send a `pane.send` of "from inside" to <name>, or a `helper.list`,
straight to the socket in MARSPOT_CONTROL and log its answer
(`ctl<TAB>pid<TAB>...`, or `control disabled` when the variable says so).  `FAKE-RAW <socket> <word>` writes one user
frame holding <word> straight into <socket>, as a process inside the
session would (`raw<TAB>pid<TAB>ok` or the error); it may appear more
than once.  A control frame that arrives on the inbox, such as a
receipt for a message refused, is logged (`control<TAB>pid<TAB>...`).  At start it logs MARSPOT_CONTROL
(`env<TAB>pid<TAB>MARSPOT_CONTROL=<value, or - when not set>`).

Environment:
  FAKE_EMBED_LOG     a file each start (`start<TAB>pid<TAB>args`) and
                     each turn (`turn<TAB>pid<TAB>text`) is appended to
  FAKE_EMBED_TURN_S  seconds a turn takes, default 1
  FAKE_EMBED_HOLD    while this file exists a turn does not end
  FAKE_EMBED_TAKE_S  seconds the stand-in waits after a turn ends before
                     it takes the next message, as an agent does on a
                     loaded machine; default 0.  A message it then takes
                     is written in the shape described above, the one
                     seen from the real claude
  FAKE_EMBED_QUEUED  when set, a message that arrives while a turn runs
                     is taken into that turn, as claude takes a message
                     sent mid-turn, logged (`queued<TAB>pid<TAB>text`),
                     with no turn of its own: `meta` writes the meta user
                     record claude 2.1.340 writes, `attachment` the
                     `queued_command` attachment record with the origin
                     inside it that earlier versions write
  FAKE_EMBED_DEAF    when set, a message that arrives between turns is
                     read and dropped, never written to the transcript,
                     as by an agent that never takes it; its frame's
                     msg_id is logged (`deaf<TAB>pid<TAB>msg_id`)
  FAKE_EMBED_SLOW_START  when this file exists at start, the stand-in
                     waits half a second before anything else, as an
                     agent does on a loaded machine
  FAKE_EMBED_LATE_TRANSCRIPT  while this file exists, a stand-in started
                     with a prompt waits, registered, before that turn: it has
                     a record and no transcript; it logs `gated<TAB>pid`
                     once it waits
  FAKE_EMBED_PEER    marspot-peer: a turn holding FAKE-HELPER runs
                     `helper start --agent claude --model m1 -- sub task`
                     with it and logs what it said (`peer<TAB>pid<TAB>...`);
                     one holding `FAKE-PANE-SEND <name>` runs
                     `pane send <name> "from inside"` (`pane<TAB>pid<TAB>...`)

An exception is logged (`crash<TAB>pid<TAB>...`) before the stand-in
exits with it.

$CLAUDE_CONFIG_DIR and the log must be under /tmp: anywhere else they
may be a real account's, and this exits.  SIGHUP or SIGTERM removes the
record and the socket.
"""
import json
import os
import re
import select
import signal
import socket
import subprocess
import sys
import time


def sandboxed(path):
    real = os.path.realpath(path)
    if not (real.startswith("/private/tmp/") or real.startswith("/tmp/")):
        sys.stderr.write("stand-in refuses to write under %s: not /tmp\n" % real)
        sys.exit(3)
    return path


args = sys.argv[1:]
conv = None
for flag in ("--session-id", "--resume"):
    if flag in args and args.index(flag) + 1 < len(args):
        conv = args[args.index(flag) + 1]
if not conv:
    sys.stderr.write("no --session-id or --resume\n")
    sys.exit(2)
config = sandboxed(os.environ["CLAUDE_CONFIG_DIR"])
log = sandboxed(os.environ.get("FAKE_EMBED_LOG", "/tmp/fake-embed-claude.log"))
turn_s = float(os.environ.get("FAKE_EMBED_TURN_S", "1"))
hold = os.environ.get("FAKE_EMBED_HOLD")
take_s = float(os.environ.get("FAKE_EMBED_TAKE_S", "0"))
queued = os.environ.get("FAKE_EMBED_QUEUED")
deaf = bool(os.environ.get("FAKE_EMBED_DEAF"))
pid = os.getpid()
slow = os.environ.get("FAKE_EMBED_SLOW_START")
if slow and os.path.exists(slow):
    time.sleep(0.5)


def note(kind, text):
    with open(log, "a") as f:
        f.write("%s\t%d\t%s\n" % (kind, pid, text))


def crashed(kind, value, tb):
    # an error goes to the session's screen, which no test reads: put it
    # in the log the failing test prints
    import traceback
    note("crash", " | ".join("".join(traceback.format_exception(kind, value, tb)).splitlines()))
    sys.__excepthook__(kind, value, tb)


sys.excepthook = crashed
note("start", " ".join(args))
note("env", "MARSPOT_CONTROL=%s" % os.environ.get("MARSPOT_CONTROL", "-"))
cwd = os.getcwd()
slug = "".join(c if c.isascii() and c.isalnum() else "-" for c in cwd)
os.makedirs(os.path.join(config, "projects", slug), exist_ok=True)
transcript = os.path.join(config, "projects", slug, conv + ".jsonl")
registry = os.path.join(config, "sessions")
os.makedirs(registry, exist_ok=True)
record = os.path.join(registry, "%d.json" % pid)
inbox = "/tmp/cc-socks/ee-%d.sock" % pid
os.makedirs(os.path.dirname(inbox), exist_ok=True)
# the path is named by this pid: a file there is left by an earlier
# stand-in of the same pid that was killed with SIGKILL, and binding over
# it would fail
try:
    os.unlink(inbox)
except FileNotFoundError:
    pass
listener = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
listener.bind(inbox)
listener.listen(8)
lstart = subprocess.run(["ps", "-o", "lstart=", "-p", str(pid)], env={"LC_ALL": "C", "TZ": "UTC"},
                        capture_output=True, text=True).stdout.strip()
now = int(time.time() * 1000)
tmp = record + ".tmp"
with open(tmp, "w") as f:
    json.dump({"pid": pid, "sessionId": conv, "cwd": cwd, "startedAt": now, "procStart": lstart,
               "version": "2.1.308", "peerProtocol": 1, "peerFeatures": ["notify_idle"], "kind": "interactive",
               "entrypoint": "cli", "pidDomain": "darwin", "messagingSocketPath": inbox,
               "name": "embed-fake-%d" % pid, "nameSource": "derived", "nameSince": now,
               "status": "idle", "updatedAt": now, "statusUpdatedAt": now}, f)
os.rename(tmp, record)


def done(*_):
    for p in (record, inbox):
        try:
            os.unlink(p)
        except OSError:
            pass
    sys.exit(0)


signal.signal(signal.SIGHUP, done)
signal.signal(signal.SIGTERM, done)


def append(rec):
    with open(transcript, "a") as f:
        f.write(json.dumps(rec) + "\n")


def run_hooks(to):
    path = args[args.index("--settings") + 1] if "--settings" in args else None
    if not path:
        note("hook", "no --settings")
        return
    with open(path) as f:
        settings = json.load(f)
    event = {"hook_event_name": "PreToolUse", "tool_name": "SendMessage", "session_id": conv,
             "tool_input": {"to": to, "message": "x"}}
    for entry in settings.get("hooks", {}).get("PreToolUse", []):
        if entry.get("matcher") != "SendMessage":
            continue
        for h in entry.get("hooks", []):
            r = subprocess.run(["/bin/sh", "-c", h["command"]], input=json.dumps(event), capture_output=True,
                               text=True, timeout=30)
            note("hook", ("%d %s" % (r.returncode, r.stdout)).replace("\n", " "))


def raw(path, word):
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.settimeout(10)
        s.connect(path)
        frame = {"msgV": 1, "msg_id": "raw-%d" % pid, "type": "user", "priority": "next", "from": "uds:" + inbox,
                 "message": {"role": "user", "content": word}}
        s.sendall((json.dumps(frame) + "\n").encode())
        s.close()
        note("raw", "ok")
    except OSError as e:
        note("raw", str(e))


def control(req):
    path = os.environ.get("MARSPOT_CONTROL")
    if not path:
        note("ctl", "no MARSPOT_CONTROL")
        return
    if path == "disabled":
        note("ctl", "control disabled")
        return
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(10)
    s.connect(path)
    s.sendall((json.dumps(req) + "\n").encode())
    answer = b""
    while not answer.endswith(b"\n"):
        chunk = s.recv(65536)
        if not chunk:
            break
        answer += chunk
    s.close()
    note("ctl", answer.decode("utf-8", "replace").strip())


def origin(frame):
    return {"kind": "peer", "from": frame.get("from", ""), "msg_id": frame.get("msg_id", "")}


def receive(timeout):
    """The user frames of one connection to the inbox, or none within
    `timeout` seconds (None: wait)."""
    try:
        ready, _, _ = select.select([listener], [], [], timeout)
    except InterruptedError:
        return []
    if not ready:
        return []
    conn, _ = listener.accept()
    conn.settimeout(5.0)
    data = b""
    try:
        while True:
            chunk = conn.recv(65536)
            if not chunk:
                break
            data += chunk
    except socket.timeout:
        pass
    conn.close()
    frames = []
    for line in data.decode("utf-8", "replace").splitlines():
        try:
            frame = json.loads(line)
        except ValueError:
            continue
        if frame.get("type") == "control":
            note("control", line)
        elif frame.get("type") == "user":
            frames.append(frame)
    return frames


def peer_record(text, frame):
    return {"type": "user", "isMeta": True, "promptSource": "system", "turnOrigin": "peer",
            "message": {"role": "user", "content": text}, "origin": origin(frame)}


def take_in(frame):
    text = frame["message"]["content"]
    note("queued", text)
    if queued == "attachment":
        append({"type": "attachment", "attachment": {"type": "queued_command", "prompt": text, "origin": origin(frame)}})
    else:
        append(peer_record(text, frame))


def turn(text, frame=None):
    note("turn", text)
    if frame is None:
        append({"type": "user", "message": {"role": "user", "content": text}})
    else:
        append(peer_record(text, frame))
    print("working on: %s" % text, flush=True)
    if "FAKE-HELPER" in text:
        r = subprocess.run([os.environ["FAKE_EMBED_PEER"], "helper", "start", "--agent", "claude", "--model", "m1",
                            "--", "sub task"], capture_output=True, text=True, timeout=30)
        note("peer", ("%d %s %s" % (r.returncode, r.stdout, r.stderr)).replace("\n", " "))
    m = re.search(r"FAKE-PANE-SEND (\S+)", text)
    if m:
        r = subprocess.run([os.environ["FAKE_EMBED_PEER"], "pane", "send", m.group(1), "from inside"],
                           capture_output=True, text=True, timeout=30)
        note("pane", ("%d %s %s" % (r.returncode, r.stdout, r.stderr)).replace("\n", " "))
    m = re.search(r"FAKE-HOOK (\S+)", text)
    if m:
        run_hooks(m.group(1))
    m = re.search(r"FAKE-CTL-SEND (\S+)", text)
    if m:
        control({"op": "pane.send", "args": {"target": m.group(1), "text": "from inside"}})
    for m in re.finditer(r"FAKE-RAW (\S+) (\S+)", text):
        raw(m.group(1), m.group(2))
    if "FAKE-CTL-LIST" in text:
        control({"op": "helper.list", "args": {}})
    if "FAKE-APPROVE" in text:
        append({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {}}]}})
        return
    end = time.time() + turn_s
    while time.time() < end or (hold and os.path.exists(hold)):
        if queued:
            for frame in receive(0.05):
                take_in(frame)
        else:
            time.sleep(0.05)
    m = re.search(r"Read the task in (\S+) and write your result to (\S+)\.$", text)
    if m:
        with open(m.group(1)) as f:
            task = f.read()
        with open(sandboxed(m.group(2)), "w") as f:
            f.write("result of: " + task)
    print("reply: %s" % text, flush=True)
    append({"type": "assistant", "message": {"role": "assistant", "content": [{"type": "text", "text": "reply: " + text}]}})
    append({"type": "system", "subtype": "turn_duration", "durationMs": int(turn_s * 1000)})


print("fake agent %d ready on %s" % (pid, conv), flush=True)
late = os.environ.get("FAKE_EMBED_LATE_TRANSCRIPT")
if late and "--" in args and os.path.exists(late):
    note("gated", conv)
    while os.path.exists(late):
        time.sleep(0.05)
if "--" in args:
    turn(" ".join(args[args.index("--") + 1:]))
while True:
    time.sleep(take_s)
    for frame in receive(None):
        if deaf:
            note("deaf", frame.get("msg_id", ""))
            continue
        turn(frame["message"]["content"], frame)
