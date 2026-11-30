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
record claude writes when a turn ends.  Messages wait their turn.

Started with `-- <prompt>`, the prompt is its first turn.  A turn whose
text says "Read the task in <file> and write your result to <file>."
writes `result of: ` and the task's text to the second file before the
turn ends, as a helper's agent does.

A message holding FAKE-APPROVE ends in a tool call no result follows,
as claude does while it waits for an approval, and the turn stays open.

Environment:
  FAKE_EMBED_LOG     a file each start (`start<TAB>pid<TAB>args`) and
                     each turn (`turn<TAB>pid<TAB>text`) is appended to
  FAKE_EMBED_TURN_S  seconds a turn takes, default 1
  FAKE_EMBED_HOLD    while this file exists a turn does not end
  FAKE_EMBED_PEER    marspot-peer: a turn holding FAKE-HELPER runs
                     `helper start --agent claude --model m1 -- sub task`
                     with it and logs what it said (`peer<TAB>pid<TAB>...`)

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
pid = os.getpid()


def note(kind, text):
    with open(log, "a") as f:
        f.write("%s\t%d\t%s\n" % (kind, pid, text))


note("start", " ".join(args))
cwd = os.getcwd()
slug = "".join(c if c.isascii() and c.isalnum() else "-" for c in cwd)
os.makedirs(os.path.join(config, "projects", slug), exist_ok=True)
transcript = os.path.join(config, "projects", slug, conv + ".jsonl")
registry = os.path.join(config, "sessions")
os.makedirs(registry, exist_ok=True)
record = os.path.join(registry, "%d.json" % pid)
inbox = "/tmp/cc-socks/ee-%d.sock" % pid
os.makedirs(os.path.dirname(inbox), exist_ok=True)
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


def turn(text):
    note("turn", text)
    append({"type": "user", "message": {"role": "user", "content": text}})
    print("working on: %s" % text, flush=True)
    if "FAKE-HELPER" in text:
        r = subprocess.run([os.environ["FAKE_EMBED_PEER"], "helper", "start", "--agent", "claude", "--model", "m1",
                            "--", "sub task"], capture_output=True, text=True, timeout=30)
        note("peer", ("%d %s %s" % (r.returncode, r.stdout, r.stderr)).replace("\n", " "))
    if "FAKE-APPROVE" in text:
        append({"type": "assistant", "message": {"role": "assistant", "content": [
            {"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {}}]}})
        return
    end = time.time() + turn_s
    while time.time() < end or (hold and os.path.exists(hold)):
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
if "--" in args:
    turn(" ".join(args[args.index("--") + 1:]))
while True:
    try:
        select.select([listener], [], [])
    except InterruptedError:
        continue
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
    for line in data.decode("utf-8", "replace").splitlines():
        try:
            frame = json.loads(line)
        except ValueError:
            continue
        if frame.get("type") == "user":
            turn(frame["message"]["content"])
