# bin/_run-leftovers.py DIR LEFTOVERS_RC LEFTOVERS_OUT LOCK_PID PREFIX... —
# the decision of bin/_run-leftovers.sh over the inputs it saved in DIR
# (before/ holds what was read when the run began).
import os, re, sys

# no __pycache__ next to the scripts on the runner
sys.dont_write_bytecode = True
import _e2e_lsreg as lsreg  # noqa: E402
from _e2e_tiles import strip, tile_entries  # noqa: E402


def read(d, n):
    p = os.path.join(d, n)
    return open(p, errors="replace").read() if os.path.exists(p) else None


def holders(text, me):
    return [m.group(1) for m in re.finditer(r"(?m)^(\d+)\t(?:heavy|gui|bench)\tholding", text) if m.group(1) != me]


def window(d, me):
    """alone, shared (another holder of the lock when the run began or at its end) or unknown"""
    seen, unread = [], []
    for n, when in (("before/status.txt", "when the run began"), ("status.txt", "at its end")):
        t = read(d, n)
        if t is None:
            unread.append("lock status %s unread" % when)
        elif holders(t, me):
            seen.append("holding %s: %s" % (when, " ".join(holders(t, me))))
    if seen:
        return "shared", seen
    return ("unknown", unread) if unread else ("alone", [])


def main(d, lrc, lout, me, prefixes):
    left, info, unread = [], [], []
    if lrc == 1:
        left += ["record: " + l for l in lout.splitlines() if l and not l.startswith("left=")]
    elif lrc != 0:
        unread.append("lsappinfo: " + (lout.strip() or "exit %d" % lrc))
    kind, why = window(d, me)
    print("window: %s%s" % (kind, " (%s)" % "; ".join(why) if why else ""))
    before = lsreg.paths(read(d, "before/lsreg.txt"))
    lsreg.check(read(d, "lsreg.txt"), before, prefixes, kind, left, info, unread)
    under = lsreg.OUR_TMP + tuple(prefixes)
    for k in ("persistent", "recent"):
        t = read(d, k + ".txt")
        if t is None:
            unread.append("defaults: com.apple.dock %s-apps could not be read" % k)
            continue
        for e in tile_entries(t):
            if e[0] and strip(e[0]).startswith(under):
                left.append("%s tile: %s" % (k, " ".join(x for x in e if x)))
    lsreg.alive(read(d, "alive.txt"), left, unread)
    print("".join("info: %s\n" % l for l in info), end="")
    print("".join("left: %s\n" % l for l in left) + "".join("unread: %s\n" % u for u in unread), end="")
    clean = 1 if left else 2 if unread else 0
    print("clean=%d" % clean)
    return clean


sys.exit(main(sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4], [strip(p) for p in sys.argv[5:]]))
