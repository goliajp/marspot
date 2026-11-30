# bin/_e2e_tcc.py — the TCC part of bin/_e2e-suite-clean.py's check: the
# requests tccd logged during a suite (AUTHREQ_* lines, ndjson), which are
# ours, and which of ours are the quiet preflights the system makes for any
# app (listed, not counted).
import json, re

from _e2e_tiles import strip


def tcc_requests(text):
    """one record per CTX line (a msgID can be reused): every service, CTX preflight value,
    RESULT and desired_auth seen, so two requests folded together never pass as one preflight;
    a prompt line without a msgID is kept under its own key"""
    reqs, seen = {}, {}
    for n, line in enumerate((text or "").splitlines()):
        try:
            msg = json.loads(line).get("eventMessage", "")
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
        r = reqs.setdefault(key, {"svcs": set(), "paths": [], "ctx": [], "prompt": False, "desired": set(), "results": 0})
        r["svcs"].update(re.findall(r"\bservice=(\w+)", msg))
        if msg.startswith("AUTHREQ_CTX"):
            r["ctx"].append(re.findall(r", preflight=(\w+),", msg))
        if msg.startswith("AUTHREQ_PROMPTING"):
            r["prompt"] = True
        if msg.startswith("AUTHREQ_RESULT"):
            r["results"] += 1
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


def check(tcc, b, under, ours, left, wide, unread):
    if tcc is None or '"finished"' not in tcc:
        unread.append("tcc log: log show did not finish")
        return
    reqs = tcc_requests(tcc)
    if not reqs and b.get("tcc_live") != "1":
        unread.append("tcc log: no request in the suite nor in the 24 h probe (predicate or format dead)")
        return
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
        (left if r["prompt"] or any(under(p) for p in r["paths"]) else wide).append(line)
