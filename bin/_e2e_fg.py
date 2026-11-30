# bin/_e2e_fg.py — the foreground-app part of bin/_e2e-suite-clean.py's check:
# which of the regular apps added during a suite are this run's.  Alone on the
# host every added app is left; an app with one of this run's paths, or whose
# pid is under the lock holder's process tree (ps.txt, `ps -Ao pid=,ppid=` read
# with the app list), is left in any window.  Only in a shared window can an
# added app be another job's: outside this run's prefixes and every marspot or
# msp- path and not under the tree, it goes to the window-wide findings (shown
# as info).  A system app (/System/ or com.apple.) the suite may have brought
# up under launchd is never another job's: in a shared window it is not read,
# like an app with no path listed, an unread tree or an unknown window.
# An app gone during the suite was running before it started, so it is under no
# process of the suite: only its name (bundle id, else path) or a path the before
# snapshot listed for that name (fg_paths) can make it ours.  One not ours is
# someone else's quitting, in any window, and only shown as info.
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


def ident(r):
    return r["bundle"] or (r["paths"] or [r["name"]])[0]


def snap(recs):
    """the before snapshot's lines of the regular apps: how many, their names, each name's paths"""
    fg, paths = [r for r in recs if r["type"] == "Foreground"], {}
    for r in fg:
        paths.setdefault(ident(r), []).extend(r["paths"])
    return ["fg=%d" % len(fg), "fg_set=" + json.dumps(sorted(map(ident, fg))), "fg_paths=" + json.dumps(paths, sort_keys=True)]


def system(r):
    return any(p.startswith(("/System/", "/private/System/")) for p in r["paths"]) or (r["bundle"] or "").startswith("com.apple.")


def check(b, c, recs, ps, me, mine, kind, left, wide, unread):
    """mine(path) is True for a path of this run; ps is the ps.txt text or None; kind is
    the window: alone, shared or unknown"""
    if "fg_set" not in b:
        unread.append("foreground apps not read before the suite")
        return
    if "fg_set" not in c:
        return
    was, now = collections.Counter(json.loads(b["fg_set"])), collections.Counter(c["fg_set"])
    added, gone = sorted((now - was).elements()), sorted((was - now).elements())
    up = parents(ps) if ps is not None and me else None
    fg = [r for r in recs or [] if r["type"] == "Foreground"]
    kept = []
    for i in added:
        r = next((r for r in fg if ident(r) == i), None)
        path = r["paths"][0] if r and r["paths"] else None
        if kind == "alone" or (r and any(mine(p) for p in r["paths"] + [r["bundle"]])) \
                or (r and up is not None and in_tree(r["pid"], me, up)):
            kept.append(i)
        elif kind != "shared":
            unread.append("foreground app added, whose cannot be told (window %s): %s %s" % (kind, i, path))
        elif path is None:
            unread.append("foreground app added, its path not listed: %s pid=%s" % (i, r and r["pid"]))
        elif up is None:
            unread.append("foreground app added, whose cannot be told (process tree not read): %s %s" % (i, path))
        elif system(r):
            unread.append("foreground system app added in a shared window, not told apart from ours: %s %s" % (i, path))
        else:
            wide.append("foreign app %s %s" % (i, path))
    paths = json.loads(b["fg_paths"])
    lost = [i for i in gone if any(mine(p) for p in [i] + paths[i])]
    for i in gone:
        if i not in lost:
            print("info: foreground app gone, not ours: %s" % i)
    if kept or lost:
        left.append("foreground apps changed: added %s, gone %s" % (kept, lost))
