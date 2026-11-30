# bin/_run-leftovers.py DIR LEFTOVERS_RC LEFTOVERS_OUT PREFIX... — the
# decision of bin/_run-leftovers.sh over the inputs it saved in DIR.
import os, sys

# no __pycache__ next to the scripts on the runner
sys.dont_write_bytecode = True
import _e2e_lsreg as lsreg  # noqa: E402
from _e2e_tiles import strip, tile_entries  # noqa: E402


def read(d, n):
    p = os.path.join(d, n)
    return open(p, errors="replace").read() if os.path.exists(p) else None


def main(d, lrc, lout, prefixes):
    left, unread = [], []
    if lrc == 1:
        left += ["record: " + l for l in lout.splitlines() if l and not l.startswith("left=")]
    elif lrc != 0:
        unread.append("lsappinfo: " + (lout.strip() or "exit %d" % lrc))
    lsreg.check(read(d, "lsreg.txt"), prefixes, left, unread)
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
    print("".join("left: %s\n" % l for l in left) + "".join("unread: %s\n" % u for u in unread), end="")
    clean = 1 if left else 2 if unread else 0
    print("clean=%d" % clean)
    return clean


sys.exit(main(sys.argv[1], int(sys.argv[2]), sys.argv[3], [strip(p) for p in sys.argv[4:]]))
