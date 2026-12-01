#!/usr/bin/env python3
"""_webpane_life.py: what the lifecycle phase of bin/test-webpane.sh reads
from the app's log.  Standard library only.  A log line is tab separated:
its time (ISO, then unix milliseconds), level, component, pid, thread, tag,
message, then `key=value` fields.

    now-ms
        Prints the time in unix milliseconds, as the log stamps it.

    wait-line LOG AFTER SECS TAG [KEY=VALUE | KEY!=VALUE]...
        Waits up to SECS for a line of TAG past line AFTER of LOG whose
        fields match every condition; prints its line number, its time in
        unix milliseconds and the line.  Exits 1 when none came.

    count LOG AFTER TAG [KEY=VALUE | KEY!=VALUE]...
        Prints how many such lines there are past line AFTER.
"""
import sys
import time


def matches(line, tag, conds):
    parts = line.split("\t")
    if len(parts) < 7 or parts[6] != tag:
        return False
    fields = dict(p.split("=", 1) for p in parts[8:] if "=" in p)
    for c in conds:
        if "!=" in c:
            k, v = c.split("!=", 1)
            if fields.get(k) == v:
                return False
        else:
            k, v = c.split("=", 1)
            if fields.get(k) != v:
                return False
    return True


def lines_after(log, after):
    try:
        lines = open(log, errors="replace").read().splitlines()
    except FileNotFoundError:
        lines = []
    return list(enumerate(lines[after:], after + 1))


def wait_line(log, after, secs, tag, conds):
    deadline = time.time() + secs
    while True:
        for n, line in lines_after(log, after):
            if matches(line, tag, conds):
                print(n, line.split("\t")[1], line)
                return
        if time.time() >= deadline:
            sys.exit(1)
        time.sleep(0.05)


if __name__ == "__main__":
    a = sys.argv[1:]
    if a[:1] == ["now-ms"]:
        print(int(time.time() * 1000))
    elif a[:1] == ["wait-line"] and len(a) >= 5:
        wait_line(a[1], int(a[2]), float(a[3]), a[4], a[5:])
    elif a[:1] == ["count"] and len(a) >= 4:
        print(sum(matches(line, a[3], a[4:]) for _, line in lines_after(a[1], int(a[2]))))
    else:
        sys.exit(__doc__)
