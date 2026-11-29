# bin/_e2e_fg.py — the foreground-app part of bin/_e2e-suite-clean.py's check:
# which of the regular apps added during a suite are this run's.  An added app
# is foreign when its bundle and executable paths are outside this run's
# prefixes and every marspot or msp- path, and its pid is not under the lock
# holder's process tree (ps.txt, `ps -Ao pid=,ppid=` read with the app list);
# another project's app opened next to the suite is shown, not counted.  An
# app with no path listed, or one whose tree cannot be read, is not read.
import collections, json


def parents(text):
    out = {}
    for line in (text or "").splitlines():
        f = line.split()
        if len(f) == 2 and f[0].isdigit() and f[1].isdigit():
            out[f[0]] = f[1]
    return out


def in_tree(pid, root, up):
    # a pid reused into a loop must not hang the check
    for _ in range(len(up) + 1):
        if pid == root:
            return True
        if pid not in up or pid in ("0", "1"):
            return False
        pid = up[pid]
    return False


def check(b, c, recs, ps, me, mine, left, unread):
    """mine(path) is True for a path of this run; ps is the ps.txt text or None"""
    if "fg_set" not in b:
        unread.append("foreground apps not read before the suite")
        return
    if "fg_set" not in c:
        return
    was, now = collections.Counter(json.loads(b["fg_set"])), collections.Counter(c["fg_set"])
    added, gone = sorted((now - was).elements()), sorted((was - now).elements())
    up = parents(ps) if ps is not None else None
    fg = [r for r in recs or [] if r["type"] == "Foreground"]
    kept = []
    for i in added:
        r = next((r for r in fg if (r["bundle"] or (r["paths"] or [r["name"]])[0]) == i), None)
        if r is None or not r["paths"]:
            unread.append("foreground app added, its path not listed: %s pid=%s" % (i, r and r["pid"]))
        elif any(mine(p) for p in r["paths"] + [r["bundle"]]):
            kept.append(i)
        elif up is None or not me:
            unread.append("foreground app added, whose cannot be told (process tree not read): %s %s" % (i, r["paths"][0]))
        elif in_tree(r["pid"], me, up):
            kept.append(i)
        else:
            print("info: foreign app %s %s" % (i, r["paths"][0]))
    if kept or gone:
        left.append("foreground apps changed: added %s, gone %s" % (kept, gone))
