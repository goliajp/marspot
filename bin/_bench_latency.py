#!/usr/bin/env python3
"""The key-to-frame rows of bin/_bench_gate.py, and their self-test.

  _bench_latency.py --self-test

Reads the reports bin/measure-latency.sh leaves in <cur-dir>/latency
(one per sandbox app, written by bin/_latency_report.py).  With three or
more runs the first is a warm-up.  Each row is the median over runs of
that run's percentile of the time from the key event to the shell's
present call returning, and, in the inbox-to-present rows, of the part
of it from the shell's reader thread decoding the core's SurfaceReady
(just before it goes into the main thread's inbox) to that present
call returning: the hop through the shell's channel, the run loop's
wake and the pass that drains the inbox and presents.

`--self-test` runs the whole gate on fabricated reports: the p99 rows
pass with the ceiling doubled and fail with it halved, a key whose
frame came after the next key fails the late-keys row, and a
measurement that stopped part way is no reading.
"""
import glob
import json
import os
import re
import sys

sys.dont_write_bytecode = True

# the stages of bin/_latency_report.py the rows read
TOTAL = "TOTAL event -> present returned"
INBOX = "of which the shell (inbox message -> present returned)"


def read_runs(cur_dir):
    """(reports in run order, why the set is not a reading or None)."""
    d = os.path.join(cur_dir, "latency")
    rc_path = os.path.join(cur_dir, "latency.rc")
    if not os.path.exists(rc_path):
        return [], "the measurement did not run"
    rc, rounds = (int(x) for x in open(rc_path).read().split())
    # type-1.ship.r<n>.json; the same directory holds type-1.ship.r<n>.cpu.json
    runs = {}
    for p in glob.glob(os.path.join(d, "type-1.ship.r*.json")):
        m = re.search(r"\.r(\d+)\.json$", p)
        if m:
            runs[int(m.group(1))] = p
    try:
        reports = [json.load(open(runs[n])) for n in sorted(runs)]
    except ValueError as e:
        return [], f"a report is not JSON ({e})"
    if rc != 0:
        return reports, f"bin/measure-latency.sh exited {rc} (see measure-latency.log)"
    if len(reports) != rounds:
        return reports, f"{len(reports)} reports for {rounds} runs"
    for r in reports:
        if TOTAL not in r.get("all keys", {}):
            return reports, "a report has no key-to-present figures"
        lost = r["keys_sent"] - r["keys_followed_to_a_present"] - r["keys_overlapping_the_next"]
        if lost:
            return reports, f"{lost} of {r['keys_sent']} keys were never followed to a present"
    return reports, None


def add_rows(baseline, cur_dir, mode, row, median, block_host):
    kf = baseline.get("key_to_frame")
    lanes = mode.removeprefix("lanes:").split(",") if mode.startswith("lanes:") else []
    if (mode != "full" and "latency" not in lanes) or not kf:
        return
    reports, broken = read_runs(cur_dir)
    used = reports[1:] if len(reports) >= 3 else reports
    host = block_host("latency")
    if broken and not host.get("invalid"):
        host = dict(host, invalid=broken)
    # a key whose frame came after the next key was pressed took over
    # 120 ms: the percentiles leave it out, so it is counted here
    late = [r.get("keys_overlapping_the_next", 0) for r in used]
    # no trials: one late key in one run is a failure, not a split verdict
    row("key-to-frame late keys", sum(late) if used else None, "keys", 0, True,
        host=host, stat="sum", note=f"per run {late}")
    for stat, key in (("p99", "p99_us_max"), ("p50", "p50_us_max")):
        xs = [r["all keys"][TOTAL][stat] for r in used] if not broken else []
        row(f"key-to-frame {stat}", median(xs) if xs else None, "µs", kf.get(key), True,
            gating=key in kf, trials=xs, host=host)
    ip = baseline.get("inbox_to_present", {})
    for stat, key in (("p99", "p99_us_max"), ("p50", "p50_us_max")):
        xs = [r["all keys"][INBOX][stat] for r in used if INBOX in r["all keys"]] if not broken else []
        # a report from before the stage existed is no reading of it
        missing = not broken and len(xs) != len(used)
        ihost = dict(host, invalid="a report has no inbox-to-present figures") \
            if missing and not host.get("invalid") else host
        row(f"inbox-to-present {stat}", median(xs) if xs and not missing else None, "µs", ip.get(key), True,
            gating=key in ip, trials=xs, host=ihost)


def self_test():
    import shutil
    import subprocess
    import tempfile
    import _size_budget

    here = os.path.dirname(os.path.abspath(__file__))
    src = json.load(open(os.path.join(here, "..", "bench", "baseline.json")))
    ceiling = src["key_to_frame"]["p99_us_max"]
    # the inbox rows are tested whether or not the baseline has a ceiling for them yet
    inbox_ceiling = src.get("inbox_to_present", {}).get("p99_us_max", ceiling // 4)
    work = tempfile.mkdtemp(prefix="marspot-gate-selftest-")
    try:
        ok = True
        env = dict(os.environ, MARSPOT_BENCH_HISTORY_DIR=os.path.join(work, "history"))

        def case(label, p99s, scale, rc=0, late=0, want=("key-to-frame p99 ", "pass"), mode="full", inbox=True):
            cur = os.path.join(work, f"cur-{label}")
            os.makedirs(os.path.join(cur, "latency"))
            for n, p99 in enumerate(p99s, 1):
                q = p99 / ceiling * inbox_ceiling
                keys = {TOTAL: {"p50": p99 / 2, "p99": p99}}
                if inbox:
                    keys[INBOX] = {"p50": q / 2, "p99": q}
                rep = {"keys_sent": 200, "keys_followed_to_a_present": 200 - late, "keys_overlapping_the_next": late,
                       "all keys": keys}
                json.dump(rep, open(os.path.join(cur, "latency", f"type-1.ship.r{n}.json"), "w"))
                json.dump({}, open(os.path.join(cur, "latency", f"type-1.ship.r{n}.cpu.json"), "w"))
            open(os.path.join(cur, "latency.rc"), "w").write(f"{rc} 4\n")
            b = json.loads(json.dumps(src))
            b["key_to_frame"]["p99_us_max"] = round(ceiling * scale)
            b.setdefault("inbox_to_present", {})["p99_us_max"] = round(inbox_ceiling * scale)
            bp = os.path.join(work, f"baseline-{label}.json")
            json.dump(b, open(bp, "w"))
            root = os.path.join(work, f"root-{label}")
            _size_budget.copy_budgets(os.path.join(here, ".."), root)
            out = subprocess.run([sys.executable, os.path.join(here, "_bench_gate.py"), bp, cur, mode, "0", root],
                                 env=env, capture_output=True, text=True).stdout
            line = [l for l in out.splitlines() if l.startswith(want[0])]
            print(f"{label}: " + (line[0] if line else f"no {want[0].strip()} row"))
            return bool(line) and want[1] in line[0]

        runs = (3 * ceiling, 0.8 * ceiling, 0.75 * ceiling, 0.7 * ceiling)
        ok &= case("ceiling doubled", runs, 2.0)
        ok &= case("ceiling halved", runs, 0.5, want=("key-to-frame p99 ", "FAIL"))
        ok &= case("a key over the gap", runs, 2.0, late=1, want=("key-to-frame late keys ", "FAIL"))
        ok &= case("measurement stopped", runs[:2], 2.0, rc=1, want=("key-to-frame p99 ", "INVALID"))
        ok &= case("inbox ceiling doubled", runs, 2.0, want=("inbox-to-present p99 ", "pass"))
        ok &= case("inbox ceiling halved", runs, 0.5, want=("inbox-to-present p99 ", "FAIL"))
        ok &= case("latency lane alone", runs, 0.5, want=("inbox-to-present p99 ", "FAIL"), mode="lanes:latency")
        ok &= case("report without the stage", runs, 2.0, want=("inbox-to-present p99 ", "INVALID"), inbox=False)
        print("SELF-TEST PASS" if ok else "SELF-TEST FAIL")
        return 0 if ok else 1
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    if sys.argv[1:] != ["--self-test"]:
        sys.exit(__doc__)
    sys.exit(self_test())
