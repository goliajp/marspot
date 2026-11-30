# bin/_e2e_lsreg.py — the LaunchServices part of the checks after a run
# (bin/_e2e-suite-clean.py, bin/_run-leftovers.py): lsreg.txt holds every
# registered bundle's path, one per line (bin/_lsregister.sh's ls_dump), and
# a registration under our /tmp prefixes or one of the run's own is left,
# whoever made it: by then the run has unregistered every bundle it copied
# (bin/_lsregister.sh drop), and nothing removes a record later.  alive.txt
# holds what the stop of the run's processes found still running after its
# bounded wait ("pid command" lines; "unread: why" when the stop itself did
# not finish).
from _e2e_tiles import strip

OUR_TMP = ("/tmp/marspot-", "/tmp/msp-e2e")


def check(text, prefixes, left, unread):
    if text is None:
        unread.append("lsregister: the database could not be read")
        return
    paths = [l for l in text.splitlines() if l.strip()]
    if not paths:
        unread.append("lsregister: no bundle in the database (not read)")
        return
    under = OUR_TMP + tuple(strip(p) for p in prefixes)
    for p in paths:
        if strip(p).startswith(under):
            left.append("registration: %s" % p)


def alive(text, left, unread):
    for line in (text or "").splitlines():
        if line.startswith("unread: "):
            unread.append("stop: " + line[len("unread: "):])
        elif line.strip():
            left.append("still running: %s" % line)
