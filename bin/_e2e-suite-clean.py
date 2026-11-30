# bin/_e2e-suite-clean.py snap DIR LOCK_PID
#                         check DIR BEFORE LEFTOVERS_RC LEFTOVERS_OUT LOCK_PID DOCK_MAX PREFIX...
# the decision of bin/_e2e-suite-clean.sh over the inputs it saved in DIR.
# snap prints the before state as key=value lines; check prints the raw
# counts, what was found and last clean=0|1|2 (also the exit status).
# CLEAN_KNOWN holds PID:PATH records listed before the run, one per line.
import collections, json, os, re, sys

# no __pycache__ next to the scripts, in this tree or a runner's copy
sys.dont_write_bytecode = True
import _e2e_dock as dock  # noqa: E402
import _e2e_fg as fg  # noqa: E402
import _e2e_lsreg as lsreg  # noqa: E402
import _e2e_tcc as tcc  # noqa: E402
from _e2e_tiles import ident, strip, tile_entries  # noqa: E402

DOCK_APP = "/System/Library/CoreServices/Dock.app"


def read(d, n):
    p = os.path.join(d, n)
    return open(p, errors="replace").read() if os.path.exists(p) else None


def records(text):
    recs, cur = [], None
    for line in text.splitlines():
        m = re.match(r'\s*\d+\) "(.*)" ASN:', line)
        if m:
            cur = {"name": m.group(1), "type": "?", "pid": "?", "paths": [], "bundle": ""}
            recs.append(cur)
            continue
        if cur is None:
            continue
        for k in ("bundle path", "executable path"):
            p = re.search(k + r'="([^"]*)"', line)
            if p:
                cur["paths"].append(strip(p.group(1)))
        b = re.search(r'bundleID="([^"]*)"', line)
        if b:
            cur["bundle"] = b.group(1)
        t = re.search(r'type="(\w+)"', line)
        if t:
            cur["type"] = t.group(1)
        p = re.search(r"pid = (-?\d+)", line)
        if p:
            cur["pid"] = p.group(1)
    return recs


def ours(s):
    return "marspot" in s.lower() or "/msp-" in s


def key(r):
    return "%s:%s" % (r["pid"], r["paths"][0] if r["paths"] else "")


def state(d):
    """the counts read now and the records, or None for the list when it is not the console login's;
    the kept and recent tiles as lists"""
    c, why = {}, []
    ls = read(d, "lsappinfo.txt")
    recs = records(ls) if ls is not None else []
    if not any(p.startswith(DOCK_APP) for r in recs for p in r["paths"]):
        why.append("lsappinfo: no list of the console login (no Dock in it)")
        recs = None
    else:
        c["fg"] = sum(r["type"] == "Foreground" for r in recs)
        # the regular apps running: a tile the Dock kept after its app went is not among
        # them, and is told by the Dock probe's index (_e2e_dock.probe_check)
        c["fg_set"] = sorted(fg.ident(r) for r in recs if r["type"] == "Foreground")
    for k, n in (("persistent", "persistent.txt"), ("recent", "recent.txt")):
        t = read(d, n)
        if t is None:
            why.append("defaults: com.apple.dock %s could not be read" % k)
        else:
            c[k] = tile_entries(t)
    return c, recs, why


# seconds before the snap in which our own take of the lock may be logged
LOOKBACK = 5


def holders(text, me):
    return [m.group(1) for m in re.finditer(r"(?m)^(\d+)\t(?:heavy|bench)\tholding", text) if m.group(1) != me]


def self_cmd(text, me):
    """this holder's command as the lock log writes it (tabs and newlines as spaces, 200 chars):
    the log lines carry no pid, so the command is how our own took line is told apart"""
    for line in (text or "").splitlines():
        f = line.split("\t", 3)
        if me and len(f) == 4 and f[0] == me and f[2].startswith("holding"):
            cmd = f[3][: -len(" [stopped]")] if f[3].endswith(" [stopped]") else f[3]
            return cmd.replace("\t", " ").replace("\n", " ")[:200]
    return None


def snap(d, me):
    c, recs, why = state(d)
    out = fg.snap(recs) if "fg" in c else []
    for k in ("persistent", "recent"):
        if k in c:
            out += ["%s=%d" % (k, len(c[k])), "%s_entries=%s" % (k, json.dumps(c[k]))]
    out += ["unread=" + w for w in why]
    out += dock.probe_snap(d, read)
    out += ["known=" + key(r) for r in recs or [] if any(ours(p) for p in r["paths"] + [r["name"]])]
    reg = lsreg.paths(read(d, "lsreg.txt"))
    if reg is not None:
        out.append("lsreg=" + json.dumps(reg))
    st = read(d, "status.txt")
    if st is not None:
        out.append("others_snap=" + " ".join(holders(st, me)))
        own = self_cmd(st, me)
        if own is not None:
            out.append("self_cmd=" + own)
    if read(d, "probe-dock.log") is not None or read(d, "probe-tcc.ndjson") is not None:
        out.append("dock_live=%d" % bool(dock.tile_lines(read(d, "probe-dock.log"))))
        out.append("tcc_live=%d" % bool(tcc.tcc_requests(read(d, "probe-tcc.ndjson"))))
    print("\n".join(out))


def window(d, b, me):
    """alone, shared (another holder seen in the lock status or log) or unknown (a source
    unread and no other holder seen), and why"""
    seen, unread = [], []
    if "others_snap" not in b:
        unread.append("lock status at snap unread")
    elif b["others_snap"].split():
        seen.append("holding at snap: " + b["others_snap"])
    st = read(d, "status.txt")
    if st is None:
        unread.append("lock status at check unread")
    elif holders(st, me):
        seen.append("holding at check: " + " ".join(holders(st, me)))
    log = read(d, "lock.log")
    if log is None or "start_epoch" not in b:
        unread.append("lock log unread")
    else:
        start, own = int(b["start_epoch"]), b.get("self_cmd") or self_cmd(st, me)
        lines = [f for f in (l.split("\t") for l in log.splitlines())
                 if len(f) > 4 and f[0].isdigit() and f[3] in ("took", "released")]
        # our own took line comes before the snap: in its second or a few before
        mine = next((i for i, f in enumerate(lines) if own is not None and f[3] == "took"
                     and f[4] == own and start - LOOKBACK <= int(f[0]) <= start), None)
        found = own is None or mine is not None
        n, odd = 0, 0
        for i, f in enumerate(lines):
            t = int(f[0])
            if i == mine or t < start:
                continue
            # a take in the start second that is not known to be ours may be ours
            if t == start and f[3] == "took" and not (own is not None and found):
                odd += 1
                continue
            n += 1
        if n:
            seen.append("%d lock take/release in the window" % n)
        if odd:
            unread.append("%d lock take in the start second, not told apart from ours" % odd)
        if not found:
            # a take we cannot tell from ours may be ours: counting it as another
            # holder would make the window shared and the machine-wide checks info
            unread.append("our own lock take not found in the lock log")
    if seen:
        return "shared", seen + unread
    return ("unknown", unread) if unread else ("alone", [])


def tiles_check(b, c, left, unread):
    """each kept or recent tile added, and each kept tile gone: the lists have a cap, so
    a new entry can push the oldest out and leave the count as it was"""
    for k in ("persistent", "recent"):
        if k + "_entries" not in b:
            unread.append("%s tiles not read before the suite" % k)
            continue
        if k not in c:
            continue
        was = collections.Counter(ident(e) for e in json.loads(b[k + "_entries"]))
        now = collections.Counter(ident(e) for e in c[k])
        shown = {ident(e): e for e in c[k]}
        for i in now - was:
            e = shown[i]
            left.append("%s tile added: %s %s" % (k, i, " ".join(e[1:])))
        for i in was - now:
            line = "%s tile gone: %s" % (k, i)
            if k == "persistent":
                left.append(line)
            else:
                print("dock: " + line)


def check(d, before, lrc, lout, me, most, prefixes):
    left, unread, wide = [], [], []
    pairs = [l.split("=", 1) for l in open(before).read().splitlines() if "=" in l] if os.path.exists(before) else []
    b = dict(pairs)
    if not pairs:
        unread.append("no before snapshot")
    known = [k for k in os.environ.get("CLEAN_KNOWN", "").split("\n") if k] + [v for k, v in pairs if k == "known"]
    known = ["%s:%s" % (k.split(":", 1)[0], strip(k.split(":", 1)[1])) for k in known if ":" in k]
    c, recs, why = state(d)
    # the app list and the tile lists carry hard conditions: unread in any window
    unread += why
    print("before: fg=%s persistent=%s recent=%s start=%s" % tuple(b.get(k, "?") for k in ("fg", "persistent", "recent", "start")))
    n = lambda k: len(c[k]) if k in c else "?"
    print("after:  fg=%s persistent=%s recent=%s" % (c.get("fg", "?"), n("persistent"), n("recent")))
    under = lambda p: any(strip(p).startswith(x) for x in prefixes)
    kind, why = window(d, b, me)
    fg.check(b, c, recs, read(d, "ps.txt"), me, lambda p: under(p) or ours(p), kind, left, wide, unread)
    tiles_check(b, c, left, unread)
    fg_same = "fg_set" in b and "fg_set" in c and json.loads(b["fg_set"]) == c["fg_set"]
    dock.probe_check(d, b, read, kind, fg_same, left, unread)
    dock.log_check(d, b, read, most, kind, left, unread)
    for r in recs or []:
        if key(r) in known:
            known.remove(key(r))
        elif any(ours(p) for p in r["paths"] + [r["name"]]):
            left.append("record: %s pid=%s %s" % (r["type"], r["pid"], (r["paths"] or [r["name"]])[0]))
    if lrc == 1:
        left += ["leftover: " + l for l in lout.splitlines()]
    elif lrc != 0:
        unread.append("leftovers: " + (lout.strip() or "exit %d" % lrc))
    tcc.check(read(d, "tcc.ndjson"), b, under, ours, left, wide, unread)
    info = []
    lsreg.check(read(d, "lsreg.txt"), json.loads(b["lsreg"]) if "lsreg" in b else None, prefixes, kind, left, info, unread)
    lsreg.alive(read(d, "alive.txt"), left, unread)
    print("".join("info: %s\n" % l for l in info), end="")
    if kind == "shared":
        print("window: shared-window (%s); only this run's paths are judged" % "; ".join(why))
        print("".join("info: %s\n" % l for l in wide), end="")
    elif kind == "unknown":
        print("window: unknown (%s); the machine-wide findings cannot be judged" % "; ".join(why))
        unread += wide
    else:
        print("window: alone")
        left = left + wide
    print("".join("left: %s\n" % l for l in left) + "".join("unread: %s\n" % u for u in unread), end="")
    # a tile left in the Dock stays until the Dock restarts, which is devops's to do
    if any(l.startswith("dock") for l in left):
        print("restore: the Dock keeps a tile this suite left; it is not restarted here (devops console restore <host>)")
    clean = 1 if left else 2 if unread else 0
    print("clean=%d" % clean)
    return clean


if sys.argv[1] == "snap":
    snap(sys.argv[2], sys.argv[3])
    sys.exit(0)
d, before, lrc, lout, me, most = sys.argv[2:8]
sys.exit(check(d, before, int(lrc), lout, me, int(most), [strip(p) for p in sys.argv[8:]]))
