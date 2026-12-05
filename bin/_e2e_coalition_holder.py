# bin/_e2e_coalition_holder.py — who LaunchServices gave a coalition to,
# read from what the system says, for a window suite whose shell's
# record lists none of its coalition's processes.
#
#   _e2e_coalition_holder.py COALITION LOG [--own-record F] [--ours PIDS] [--info F]
#
# LOG is launchservicesd's log since the run began (`log show --style
# compact`).  The holder is the record of the last "Setting coalitionID
# to COALITION ... application LSASN:{X}" with no later ClearCoalitions
# of X for that coalition.  It is named by the log (applicationCheckIn
# of X, or UpdateInformationAtCheckIn of asn X) or, failing that, by
# `lsappinfo info ASN:X:` saved in --info.  --own-record is lsappinfo's
# record of the shell; --ours the pids of the app and its panes.
#
# Exit 0: a record that is not ours holds it; prints "name<TAB>pid<TAB>asn",
# then the log lines that say so.  Exit 1: no such evidence; prints why.
# Exit 2 (only without --info): the log names a holder it does not name;
# prints its asn, for `lsappinfo info` and a second call with --info.
# Everything read here is the output of system tools: a line that does
# not match is skipped, never guessed at.
import re
import sys

ASN = r"0x[0-9a-f]+-0x[0-9a-f]+"
SET = re.compile(r"Setting coalitionID to (\d+) for (?:leader pid (\d+) for )?application LSASN:\{(%s)\}" % ASN)
CLEAR = re.compile(r"ClearCoalitions: app=LSASN:\{(%s)\}[^,]*, clearing fCoalition=(\d+)" % ASN)
CHECKIN = re.compile(r'applicationCheckIn: app=LSASN:\{(%s)\}/\S* pid=(\d+) "([^"]+)"' % ASN)
UPDATE = re.compile(r'UpdateInformationAtCheckIn.*? App:"([^"]+)" asn:(%s) pid:(\d+)' % ASN)
INFO_HEAD = re.compile(r'^\s*"([^"]+)" ASN:(%s):' % ASN)
INFO_PID = re.compile(r"^\s*pid = (\d+) ")


def holder(c, lines):
    """the asn, leader pid or None, and the line of the record that holds c, or None"""
    held = None
    for l in lines:
        m = SET.search(l)
        if m and m.group(1) == c:
            held = (m.group(3), m.group(2), l)
            continue
        m = CLEAR.search(l)
        if m and held and m.group(1) == held[0] and m.group(2) == c:
            held = None
    return held


def named_by_log(asn, lines):
    """(name, pid, line) for asn from its check-in lines, or None"""
    for l in lines:
        m = CHECKIN.search(l)
        if m and m.group(1) == asn:
            return m.group(3), m.group(2), l
        m = UPDATE.search(l)
        if m and m.group(2) == asn:
            return m.group(1), m.group(3), l
    return None


def named_by_info(asn, text):
    """(name, pid) from `lsappinfo info ASN:asn:`, or None"""
    name = pid = None
    for l in text.splitlines():
        m = INFO_HEAD.match(l)
        if m:
            if m.group(2) != asn:
                return None
            name = m.group(1)
        m = INFO_PID.match(l)
        if m and name:
            pid = m.group(1)
    return (name, pid) if name else None


def own_asn(text):
    m = re.search(r"ASN:(%s):" % ASN, text or "")
    return m.group(1) if m else None


def ours(name, pid, pids):
    # the app and its binaries go by marspot names; the suite's own
    # programs (ownprobe, ownagent, ownother) by own*
    return re.search("marspot", name, re.I) is not None or name.startswith("own") or (pid is not None and pid in pids)


def main(argv):
    if len(argv) < 3 or not argv[1].isdigit():
        print("usage: _e2e_coalition_holder.py COALITION LOG [--own-record F] [--ours PIDS] [--info F]")
        return 1
    c, log = argv[1], argv[2]
    opts = dict(zip(argv[3::2], argv[4::2]))
    lines = open(log, errors="replace").read().splitlines()
    pids = set((opts.get("--ours") or "").split())
    held = holder(c, lines)
    if held is None:
        print("launchservicesd gave coalition %s to no record that still has it" % c)
        return 1
    asn, leader, set_line = held
    own = own_asn(open(opts["--own-record"], errors="replace").read()) if "--own-record" in opts else None
    if asn == own:
        print("launchservicesd gave coalition %s to the shell's own record (LSASN %s)" % (c, asn))
        return 1
    found = named_by_log(asn, lines)
    evidence = [set_line] + ([found[2]] if found else [])
    if found:
        name, pid = found[0], found[1]
    elif "--info" in opts:
        got = named_by_info(asn, open(opts["--info"], errors="replace").read())
        if got is None:
            print("launchservicesd gave coalition %s to LSASN %s, which neither its log nor lsappinfo names" % (c, asn))
            return 1
        name, pid = got
        evidence.append("lsappinfo info ASN:%s: names \"%s\" pid %s" % (asn, name, pid or "?"))
    else:
        print(asn)
        return 2
    pid = pid or leader
    if ours(name, pid, pids):
        print("launchservicesd gave coalition %s to a record of ours: \"%s\" pid %s (LSASN %s)" % (c, name, pid or "?", asn))
        return 1
    print("%s\t%s\t%s" % (name, pid or "?", asn))
    for l in evidence:
        print(l.strip())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
