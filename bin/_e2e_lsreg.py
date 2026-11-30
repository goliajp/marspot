# bin/_e2e_lsreg.py — the LaunchServices part of the checks after a run
# (bin/_e2e-suite-clean.py, bin/_run-leftovers.py): lsreg.txt holds every
# registered bundle's path, one per line (bin/_lsregister.sh's ls_dump).
# By then the run has unregistered every bundle it copied
# (bin/_lsregister.sh drop), and nothing removes a record later.  A
# registration listed before the run is info (still said).  A new one
# under one of the run's own prefixes is left; under our other /tmp
# prefixes it is another run's: left when the run had the lock alone,
# info when another job held it beside the run, unread when that is not
# known.
# alive.txt holds what the stop of the run's processes found still running
# after its bounded wait ("pid command" lines; "unread: why" when the stop
# itself did not finish).
from _e2e_tiles import strip

OUR_TMP = ("/tmp/marspot-", "/tmp/msp-e2e")


def under(p, prefix):
    """p under prefix: a prefix not ending in - / or . ends where p does or at one of those"""
    if not p.startswith(prefix):
        return False
    return prefix[-1:] in "-/." or p[len(prefix):][:1] in ("", "-", "/", ".")


def paths(text):
    """the paths of a dump, or None for a dump not read"""
    if text is None:
        return None
    return [strip(l) for l in text.splitlines() if l.strip()] or None


def check(text, before, prefixes, kind, left, info, unread):
    """before: paths() of the dump read before the run; kind: alone, shared or unknown"""
    if text is None:
        unread.append("lsregister: the database could not be read")
        return
    now = [l for l in text.splitlines() if l.strip()]
    if not now:
        unread.append("lsregister: no bundle in the database (not read)")
        return
    if before is None:
        unread.append("lsregister: the registrations before the run were not read")
    was = set(before or [])
    own = [strip(p) for p in prefixes]
    for p in now:
        s = strip(p)
        mine = any(under(s, x) for x in own)
        if not mine and not s.startswith(OUR_TMP):
            continue
        if s in was:
            info.append("registration from before the run: %s" % p)
        elif mine or kind == "alone":
            left.append("registration: %s" % p)
        elif kind == "shared":
            info.append("registration of another run: %s" % p)
        else:
            unread.append("registration outside this run's prefixes, the lock window unknown: %s" % p)


def alive(text, left, unread):
    for line in (text or "").splitlines():
        if line.startswith("unread: "):
            unread.append("stop: " + line[len("unread: "):])
        elif line.strip():
            left.append("still running: %s" % line)
