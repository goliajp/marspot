# bin/_e2e_coalition_holder.py — who LaunchServices gave a coalition to,
# read from what the system says, for a window suite whose shell's
# record lists none of its coalition's processes.
#
#   _e2e_coalition_holder.py COALITION LOG --since TS [--own-record F] [--ours PIDS] [--info F]
#
# LOG is launchservicesd's log (`log show --style compact`); only its
# lines stamped at or after TS ("YYYY-MM-DD HH:MM:SS.mmm", local time,
# the start of the state being judged) count.  The candidate is the
# record X of the last "Setting coalitionID to COALITION ... application
# LSASN:{X}" with no later ClearCoalitions of X for that coalition.  The
# log cannot show every release (a ClearCoalitions of another record
# with "N related coalitions" names none of them), so X counts as the
# holder only when both
#   - launchservicesd refused the coalition to the shell's own record
#     (--own-record) after X was given it ("Another running application
#     is in the same coalition COALITION already, LSASN:{shell}"); a
#     refusal of any other record (a second instance, say) says nothing
#     about the shell, and
#   - `lsappinfo info ASN:X:`, saved in --info and read now, still has
#     X's record, it shows "coalition: COALITION", it is not marked
#     exited, and its pid is alive at judgement.
# It is named by its check-in line in the log or by that record.
# --own-record is lsappinfo's record of the shell; --ours the pids of
# the app and its panes.
#
# Exit 0: a record that is not ours holds it; prints "name<TAB>pid<TAB>asn",
# then the lines that say so.  Exit 1: no such evidence; prints why.
# Exit 2 (only without --info): prints the candidate's asn, for
# `lsappinfo info` and a second call with --info.
# Everything read here is the output of system tools: a line that does
# not match is skipped, never guessed at.
import os
import re
import sys

ASN = r"0x[0-9a-f]+-0x[0-9a-f]+"
STAMP = re.compile(r"^(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d\.\d{3}) ")
SET = re.compile(r"Setting coalitionID to (\d+) for (?:leader pid (\d+) for )?application LSASN:\{(%s)\}" % ASN)
CLEAR = re.compile(r"ClearCoalitions: app=LSASN:\{(%s)\}[^,]*, clearing fCoalition=(\d+)" % ASN)
REFUSED = re.compile(r"Another running application is in the same coalition (\d+) already, LSASN:\{(%s)\}" % ASN)
CHECKIN = re.compile(r'applicationCheckIn: app=LSASN:\{(%s)\}/\S* pid=(\d+) "([^"]+)"' % ASN)
UPDATE = re.compile(r'UpdateInformationAtCheckIn.*? App:"([^"]+)" asn:(%s) pid:(\d+)' % ASN)
INFO_HEAD = re.compile(r'^\s*"([^"]+)" ASN:(%s):' % ASN)
INFO_PID = re.compile(r"^\s*pid = (\d+) ")
# lsappinfo keeps an exited app's record, coalition and all, and marks
# its pid line "(exited...)", e.g. "(exited-with-subordinates)"
INFO_EXITED = re.compile(r"\(exited[^)]*\)")
INFO_COALITION = re.compile(r"^\s*coalition: (\d+)\b")
USAGE = "usage: _e2e_coalition_holder.py COALITION LOG --since TS [--own-record F] [--ours PIDS] [--info F]"


def since(lines, ts):
    """the lines stamped at or after ts; unstamped ones are dropped"""
    out = []
    for l in lines:
        m = STAMP.match(l)
        if m and m.group(1) >= ts:
            out.append(l)
    return out


def holder(c, lines):
    """(asn, leader pid or None, line, index) of the last record given c and not cleared of it, or None"""
    held = None
    for i, l in enumerate(lines):
        m = SET.search(l)
        if m and m.group(1) == c:
            held = (m.group(3), m.group(2), l, i)
            continue
        m = CLEAR.search(l)
        if m and held and m.group(1) == held[0] and m.group(2) == c:
            held = None
    return held


def refused_after(c, own, lines, i):
    """the first line after index i where launchservicesd refused c to the record own, or None"""
    for l in lines[i + 1:]:
        m = REFUSED.search(l)
        if m and m.group(1) == c and m.group(2) == own:
            return l
    return None


def alive(pid):
    try:
        os.kill(int(pid), 0)
    except ProcessLookupError:
        return False
    except PermissionError:
        return True
    return True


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


def info_record(asn, text):
    """(name, pid or None, coalition or None, exited) from `lsappinfo info ASN:asn:`, or None"""
    name = pid = coalition = None
    exited = False
    for l in text.splitlines():
        m = INFO_HEAD.match(l)
        if m:
            if m.group(2) != asn:
                return None
            name = m.group(1)
            continue
        if name is None:
            continue
        m = INFO_PID.match(l)
        if m:
            pid = m.group(1)
            exited = INFO_EXITED.search(l) is not None
        m = INFO_COALITION.match(l)
        if m:
            coalition = m.group(1)
    return (name, pid, coalition, exited) if name else None


def own_asn(text):
    m = re.search(r"ASN:(%s):" % ASN, text or "")
    return m.group(1) if m else None


def ours(name, pid, pids):
    # the app and its binaries go by marspot names; the suite's own
    # programs (ownprobe, ownagent, ownother) by own*
    return re.search("marspot", name, re.I) is not None or name.startswith("own") or (pid is not None and pid in pids)


def verdict(c, lines, opts):
    """(exit code, output lines)"""
    held = holder(c, lines)
    if held is None:
        return 1, ["launchservicesd gave coalition %s to no record that still has it, since %s" % (c, opts["--since"])]
    asn, _, set_line, i = held
    own = own_asn(open(opts["--own-record"], errors="replace").read()) if "--own-record" in opts else None
    if asn == own:
        return 1, ["launchservicesd gave coalition %s to the shell's own record (LSASN %s)" % (c, asn)]
    if own is None:
        return 1, ["no record of the shell to tell whose refusal of coalition %s counts" % c]
    refused = refused_after(c, own, lines, i)
    if refused is None:
        return 1, ["launchservicesd gave coalition %s to LSASN %s and refused it to the shell's record (LSASN %s) nowhere after that" % (c, asn, own)]
    if "--info" not in opts:
        return 2, [asn]
    rec = info_record(asn, open(opts["--info"], errors="replace").read())
    if rec is None:
        return 1, ["lsappinfo has no record LSASN %s now, which launchservicesd gave coalition %s" % (asn, c)]
    if rec[2] != c:
        return 1, ["lsappinfo's record LSASN %s \"%s\" is in coalition %s now, not %s" % (asn, rec[0], rec[2] or "(none shown)", c)]
    if rec[3]:
        return 1, ["lsappinfo's record LSASN %s \"%s\" pid %s is of an exited app" % (asn, rec[0], rec[1] or "?")]
    if rec[1] is None or int(rec[1]) <= 0 or not alive(rec[1]):
        return 1, ["lsappinfo's record LSASN %s \"%s\" has no live pid now (pid %s)" % (asn, rec[0], rec[1] or "none shown")]
    found = named_by_log(asn, lines)
    name = found[0] if found else rec[0]
    pid = rec[1]
    if ours(name, pid, set((opts.get("--ours") or "").split())) or ours(rec[0], pid, set()):
        return 1, ["launchservicesd gave coalition %s to a record of ours: \"%s\" pid %s (LSASN %s)" % (c, name, pid or "?", asn)]
    evidence = [set_line, refused] + ([found[2]] if found else [])
    evidence.append("lsappinfo info ASN:%s: \"%s\" pid %s coalition: %s" % (asn, rec[0], rec[1] or "?", rec[2]))
    return 0, ["%s\t%s\t%s" % (name, pid or "?", asn)] + [l.strip() for l in evidence]


def main(argv):
    opts = dict(zip(argv[3::2], argv[4::2]))
    if len(argv) < 3 or not argv[1].isdigit() or not re.match(STAMP.pattern[1:-1] + "$", opts.get("--since", "")):
        print(USAGE)
        return 1
    lines = since(open(argv[2], errors="replace").read().splitlines(), opts["--since"])
    rc, out = verdict(argv[1], lines, opts)
    print("\n".join(out))
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv))
