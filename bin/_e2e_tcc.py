# bin/_e2e_tcc.py — the TCC part of bin/_e2e-suite-clean.py's check: the
# requests tccd logged during a suite (AUTHREQ_* lines, ndjson, captured by
# bin/_tcc-stream.sh), which are ours, and which of ours are the quiet
# preflights the system makes for any app (listed, not counted).  As a
# program, for bin/_tcc-stream.sh and bin/_tcc-prompts.sh:
#
#   seen FILE PID SECS              exit 0 once PID's witness request is in
#                                   FILE whole, 1 when not within SECS
#   prompts FILE START END PREFIX   what bin/_tcc-prompts.sh prints
import json, re, sys, time

# no __pycache__ next to the scripts, in this tree or a runner's copy
sys.dont_write_bytecode = True
from _e2e_tiles import strip  # noqa: E402


def tcc_requests(text):
    """one record per CTX line (a msgID can be reused): every service, CTX preflight value,
    RESULT and desired_auth seen, so two requests folded together never pass as one preflight;
    a prompt line without a msgID is kept under its own key"""
    reqs, seen = {}, {}
    for n, line in enumerate((text or "").splitlines()):
        try:
            e = json.loads(line)
            msg, t = e.get("eventMessage", ""), e.get("timestamp", "?")
        except (ValueError, AttributeError):
            continue
        m = re.search(r"msgID=([^,]+)", msg)
        if not m and not msg.startswith("AUTHREQ_PROMPTING"):
            continue
        # a client may reuse a msgID for its next request: each CTX line starts a new one, and
        # the lines after it attach to the newest
        key = m.group(1) if m else "!prompt-%d" % n
        if msg.startswith("AUTHREQ_CTX") and key in seen:
            seen[key] += 1
        seen.setdefault(key, 0)
        key = "%s#%d" % (key, seen[key])
        r = reqs.setdefault(key, {"t": t[:19], "kinds": [], "svcs": set(), "paths": [], "ctx": [], "prompt": False, "desired": set(),
                                  "results": 0, "auth": None})
        r["svcs"].update(re.findall(r"\bservice=(\w+)", msg))
        kind = msg.split(":", 1)[0][len("AUTHREQ_"):]
        if kind not in r["kinds"]:
            r["kinds"].append(kind)
        if msg.startswith("AUTHREQ_CTX"):
            r["ctx"].append(re.findall(r", preflight=(\w+),", msg))
        if msg.startswith("AUTHREQ_PROMPTING"):
            r["prompt"] = True
        if msg.startswith("AUTHREQ_RESULT"):
            r["results"] += 1
            a = re.search(r"authValue=(\d+), authReason=(\d+)", msg)
            r["auth"] = (int(a.group(1)), int(a.group(2))) if a else None
        r["desired"].update(int(a) for a in re.findall(r"\bdesired_auth=(\d+)", msg))
        # responsible, accessing and requesting each name a binary_path
        for p in re.findall(r"(?:binary|responsible)_path=([^,}]+)", msg):
            if strip(p) not in r["paths"]:
                r["paths"].append(strip(p))
    for k, r in reqs.items():
        r["svc"] = ",".join(sorted(r["svcs"])) or "?"
        # interleaved requests under one msgID may leave a CTX without its own paths: it takes
        # every path seen under that msgID, so a request of ours is never dropped as not ours
        for o, q in reqs.items():
            if o != k and o.split("#")[0] == k.split("#")[0]:
                r["paths"] += [p for p in q["paths"] if p not in r["paths"]]
    return reqs


QUIET_SERVICES = {"kTCCServiceListenEvent", "kTCCServiceScreenCapture"}
SYSPOLICYD = "/usr/libexec/syspolicyd"

def quiet_preflight(r, under):
    """the input-monitoring and screen-recording preflights AppKit and the window server make
    (the latter before the shell captures its own window), and Gatekeeper's developer-tool
    preflight when a binary of this run first runs: they ask, never prompt and
    record nothing; any other request is a finding"""
    if not (len(r["svcs"]) == 1 and r["ctx"] == [["yes"]] and r["results"] == 1
            and not r["prompt"] and r["desired"] == {0}):
        return False
    if r["svcs"] <= QUIET_SERVICES:
        return True
    # a binary under this run's scratch prefix or this run's remote copy, which Gatekeeper
    # checks the first time it runs
    return (r["svcs"] == {"kTCCServiceDeveloperTool"} and SYSPOLICYD in r["paths"]
            and any(under(p) for p in r["paths"] if p != SYSPOLICYD))


def witness_key(reqs, pid):
    """the whole preflight the witness process PID made (a msgID starts with the asking pid)"""
    for k, r in reqs.items():
        if k.startswith("%s." % pid) and r["paths"] and r["svcs"] <= QUIET_SERVICES and quiet_preflight(r, lambda p: False):
            return k
    return None


def answer(text):
    """the witness pid bin/_tcc-stream.sh printed, or None and why there is none"""
    a = dict(l.split("=", 1) for l in (text or "").splitlines() if "=" in l)
    if a.get("witness"):
        return a["witness"], None
    return None, a.get("unread", "no witness request was made")


def capture_unread(text, reqs, start, end):
    """why the capture cannot be taken as every request between the two witnesses: each must
    be in it whole, the stream must have reported no loss, and no request that began after the
    first may lack the line that says whose it is"""
    if text is None:
        return ["there is none"]
    keys = {}
    for name, ans in (("before", start), ("after", end)):
        pid, why = answer(ans)
        if pid is not None:
            keys[name] = witness_key(reqs, pid)
            if keys[name] is None:
                why = "the witness request (pid %s) is not in it whole" % pid
        if why:
            # nothing after a capture that did not start says more
            return ["%s the run: %s" % (name, why)]
    out, lost, odd = [], 0, []
    for line in text.splitlines():
        if not line.strip() or line.startswith("Filtering the log data"):
            continue
        try:
            lost += json.loads(line).get("eventType") == "lossEvent"
        except (ValueError, AttributeError):
            odd.append(line)
    if lost:
        out.append("the stream reported %d loss(es)" % lost)
    if odd:
        out.append("%d line(s) are no log event: %s" % (len(odd), odd[0][:120]))
    order = list(reqs)
    for k in order[order.index(keys["before"]):]:
        if k.startswith("!"):
            continue
        if not reqs[k]["paths"]:
            out.append("request %s has no attribution line, only %s: whose it is cannot be told"
                       % (k.split("#")[0], " ".join(reqs[k]["kinds"])))
        elif any(unknown(p) for p in reqs[k]["paths"]):
            out.append("request %s names a redacted path (%s): whose it is cannot be told"
                       % (k.split("#")[0], next(p for p in reqs[k]["paths"] if unknown(p))))
    return out


def could_be_quiet(r, under):
    """nothing this request's lines say rules out a quiet preflight: a capture that lost lines
    may have lost the rest of one, but never turns any other request into one"""
    return (not r["prompt"] and all(c == ["yes"] for c in r["ctx"])
            and r["svcs"] <= QUIET_SERVICES | {"kTCCServiceDeveloperTool"} and r["desired"] <= {0}
            # Gatekeeper's preflight is quiet only for a binary of this run
            and not ("kTCCServiceDeveloperTool" in r["svcs"] and r["paths"]
                     and not (SYSPOLICYD in r["paths"] and any(under(p) for p in r["paths"] if p != SYSPOLICYD))))


def unknown(p):
    """a path tccd redacted (<private>) or wrote short names no binary"""
    return not p.startswith("/")


def lacks(r):
    """the lines a whole request has that this one does not"""
    return [n for n, have in (("CTX", r["ctx"]), ("RESULT", r["results"])) if not have]


def check(tcc, start, end, under, ours, left, wide, unread):
    """start, end: what bin/_tcc-stream.sh printed before and after the suite"""
    reqs = tcc_requests(tcc)
    lossy = capture_unread(tcc, reqs, start, end)
    unread += ["tcc capture: " + w for w in lossy]
    mine = [r for k, r in reqs.items() if k.startswith("!") or any(ours(p) for p in r["paths"])]
    quiet = [r for r in mine if quiet_preflight(r, under)]
    count = lambda svc: sum(1 for r in quiet if r["svcs"] == {svc})
    print("tcc: requests=%d ours=%d listen_event_preflights=%d screen_capture_preflights=%d"
          " developer_tool_preflights=%d" % (len(reqs), len(mine), count("kTCCServiceListenEvent"),
          count("kTCCServiceScreenCapture"), count("kTCCServiceDeveloperTool")))
    for r in mine:
        line = "tcc: %s %s" % (r["svc"], " ".join(r["paths"]))
        if r in quiet:
            print("info: " + line + " (preflight, no prompt)")
            continue
        if lacks(r):
            line += " (no %s line)" % " or ".join(lacks(r))
        # a capture known to have lost lines may have lost this request's
        if lossy and lacks(r) and could_be_quiet(r, under):
            unread.append(line)
        else:
            (left if r["prompt"] or any(under(p) for p in r["paths"]) else wide).append(line)


def prompts(text, start, end, prefix):
    """bin/_tcc-prompts.sh's lines and exit status"""
    reqs = tcc_requests(text)
    why = capture_unread(text, reqs, start, end)
    mine = [r for r in reqs.values() if any(p.startswith(strip(prefix)) for p in r["paths"])]
    asked = stored = 0
    for r in mine:
        if r["prompt"]:
            asked += 1
            print("prompt %s  %s" % (r["t"], r["svc"]))
        elif lacks(r):
            why.append("a request of the app's has no %s line: %s %s" % (" or ".join(lacks(r)), r["t"], r["svc"]))
        elif r["auth"] and r["auth"][1] in (2, 3, 4, 6, 7):
            stored += 1
            print("stored %s  %s  authValue=%d authReason=%d" % ((r["t"], r["svc"]) + r["auth"]))
    print("requests=%d prompts=%d stored=%d witness=%d" % (len(mine), asked, stored, len(reqs)))
    for w in why:
        print("cannot see: the tcc capture: " + w, file=sys.stderr)
    return 2 if why else 0


def slurp(path):
    try:
        return open(path, errors="replace").read()
    except FileNotFoundError:
        return None


def seen(path, pid, secs):
    until = time.monotonic() + secs
    while witness_key(tcc_requests(slurp(path)), pid) is None:
        if time.monotonic() >= until:
            return 1
        time.sleep(0.2)
    return 0


if __name__ == "__main__":
    a = sys.argv[1:]
    sys.exit(seen(a[1], a[2], float(a[3])) if a[0] == "seen" else prompts(slurp(a[1]), *a[2:5]))
