#!/usr/bin/env python3
"""Binary size budgets: one absolute budget per binary per product minor version.

  _size_budget.py binaries                 the binaries that carry a budget
  _size_budget.py check [root]             is every budget backed by its table
  _size_budget.py raw <map> <bin-file> <name> <out.tsv> [root]
                                           module table from a link map, no budget yet
  _size_budget.py set <name> <budget> <raw.tsv> [root]
                                           write the budget and its size-change table
  _size_budget.py --self-test

Budgets live in bench/size-budget.json:

  {"0.18": {"marspot-shell": {"budget": 7340032, "measured": 6362976}, ...}}

The key is the product minor version (Cargo.toml [package] version
without the patch).  A version with no key of its own runs under the
newest lower one.  Under its budget a bench run changes no tracked
file; over it the size row fails.  Nothing measures its way into a
budget: `--update-baseline` does not touch it.

A budget is accepted only with its table, and the bench refuses the
whole set when one does not match.  The table for minor M and binary
B is bench/size-tables/M/B.tsv, and it matches when its header names
B and a version of minor M, its `budget` equals the budget, its
`file_bytes` equals the entry's `measured`, its module rows add up to
`file_bytes` with no negative leftover, `measured` is not over
`budget`, and its `checksum` (written by `set`, over the rows, the
budget, the file size and the previous budget) still holds, so an
edit of the header alone fails.  `previous_budget` is the budget the
entry replaced: a budget above it is accepted only when `measured`
is above it too (a raise must be needed by the build), and `none`
only when no lower minor has a budget for B.  So raising a budget is
one commit with the new number and the table of the build that
needed it: `bin/bench-remote.sh --size-tables` links the budgeted
binaries with a map on the bench host and brings back raw tables in
bench/remote-runs/<ts>/size-tables/; `set` turns one into the
committed table, with the change per module against the table it
replaces.

Every run's sizes also go to <history-dir>/size-history.tsv (see
append_history), which is not tracked.
"""
import hashlib
import json
import os
import re
import sys
import tempfile

sys.dont_write_bytecode = True
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import _size_map  # noqa: E402

BINARIES = ("marspot-shell", "marspot-core", "marspot-session", "marspot-peer", "marspot-mail")
BUDGET_FILE = os.path.join("bench", "size-budget.json")
TABLE_DIR = os.path.join("bench", "size-tables")
HISTORY_FILE = "size-history.tsv"
HISTORY_COLUMNS = ("ts", "commit") + BINARIES + ("shell_prod_lines",)
HISTORY_KEEP = 5000
ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def product_version(root):
    text = open(os.path.join(root, "Cargo.toml")).read()
    pkg = text.split("[package]", 1)[1].split("\n[", 1)[0]
    return re.search(r'^version\s*=\s*"([^"]+)"', pkg, re.M).group(1)


def minor_of(version):
    return ".".join(version.split(".")[:2])


def _minor_key(minor):
    return tuple(int(x) for x in minor.split("."))


def load(root):
    return json.load(open(os.path.join(root, BUDGET_FILE)))


def minor_in_force(budgets, minor):
    """The budget key a product minor runs under: its own, else the newest lower one."""
    keys = [k for k in budgets if re.fullmatch(r"\d+\.\d+", k)]
    lower = [k for k in keys if _minor_key(k) <= _minor_key(minor)]
    return max(lower, key=_minor_key) if lower else None


def _table_minor(root, minor, name, below=False):
    """The newest minor at (or below) `minor` with a table on disk for `name`."""
    d = os.path.join(root, TABLE_DIR)
    keys = [k for k in (os.listdir(d) if os.path.isdir(d) else []) if re.fullmatch(r"\d+\.\d+", k)
            and os.path.exists(table_path(root, k, name))
            and (_minor_key(k) < _minor_key(minor) if below else _minor_key(k) <= _minor_key(minor))]
    return max(keys, key=_minor_key) if keys else None


def table_path(root, minor, name):
    return os.path.join(root, TABLE_DIR, minor, f"{name}.tsv")


def read_table(path):
    head, rows = {}, {}
    for line in open(path):
        line = line.rstrip("\n")
        if line.startswith("# "):
            k, _, v = line[2:].partition("\t")
            head[k] = v
        elif line and not line.startswith("module\t"):
            cols = line.split("\t")
            rows[cols[0]] = int(cols[1])
    return head, rows


def check(root):
    """Problems with the budgets in bench/size-budget.json; empty when every one matches."""
    budgets = load(root)
    problems = []
    for minor, entries in budgets.items():
        if minor.startswith("_"):
            continue
        if not re.fullmatch(r"\d+\.\d+", minor):
            problems.append(f"{minor!r} is not a product minor version")
            continue
        for name, e in entries.items():
            problems += _check_entry(root, minor, name, e)
    current = minor_of(product_version(root))
    in_force = minor_in_force(budgets, current)
    for name in BINARIES:
        if in_force is None or name not in budgets[in_force]:
            problems.append(f"{name} has no budget for product version {current}")
    return problems


def _check_entry(root, minor, name, e):
    where = f"{name} {minor}"
    if not (isinstance(e, dict) and isinstance(e.get("budget"), int)
            and isinstance(e.get("measured"), int)):
        return [f"{where}: entry needs integer budget and measured"]
    path = table_path(root, minor, name)
    if not os.path.exists(path):
        return [f"{where}: budget {e['budget']} has no size table ({os.path.relpath(path, root)})"]
    head, rows = read_table(path)
    out = []
    if head.get("binary") != name:
        out.append(f"{where}: table is for {head.get('binary')!r}")
    if minor_of(head.get("version", "")) != minor:
        out.append(f"{where}: table is for version {head.get('version')!r}")
    if head.get("budget") != str(e["budget"]):
        out.append(f"{where}: budget {e['budget']} but its table was written for {head.get('budget')!r}")
    if head.get("file_bytes") != str(e["measured"]):
        out.append(f"{where}: measured {e['measured']} but its table read {head.get('file_bytes')!r}")
    elif sum(rows.values()) != e["measured"]:
        out.append(f"{where}: table rows add up to {sum(rows.values())}, not {e['measured']}")
    if rows.get(_size_map.UNMAPPED, 0) < 0:
        out.append(f"{where}: table rows count {-rows[_size_map.UNMAPPED]} bytes more than the file")
    if e["measured"] > e["budget"]:
        out.append(f"{where}: measured {e['measured']} is over its own budget {e['budget']}")
    if head.get("checksum") != checksum(head, rows):
        out.append(f"{where}: table checksum does not hold: not written by `set`, or edited since")
    return out + _check_raise(root, minor, name, e, head.get("previous_budget"))


def _check_raise(root, minor, name, e, prev):
    where = f"{name} {minor}"
    if prev == "none":
        lower = [k for k, v in load(root).items() if re.fullmatch(r"\d+\.\d+", k)
                 and _minor_key(k) < _minor_key(minor) and name in v]
        lower += [k for k in [_table_minor(root, minor, name, below=True)] if k]
        return [f"{where}: previous_budget none, but {lower[0]} has a budget"] if lower else []
    if not (prev or "").isdigit():
        return [f"{where}: table records no previous_budget"]
    if e["budget"] > int(prev) and e["measured"] <= int(prev):
        return [f"{where}: budget raised from {prev} to {e['budget']}, but measured "
                f"{e['measured']} fits {prev}: a raise must be needed by the build"]
    return []


def checksum(head, rows):
    """sha256 over what a budget rests on: the rows, the budget, the file size, the previous budget."""
    h = hashlib.sha256()
    for k in ("binary", "version", "file_bytes", "budget", "previous_budget"):
        h.update(f"{k}\t{head.get(k)}\n".encode())
    # a module only the previous table had is written as a row of 0 bytes;
    # it is no part of what the budget rests on
    for k in sorted(k for k, v in rows.items() if v):
        h.update(f"{k}\t{rows[k]}\n".encode())
    return "sha256:" + h.hexdigest()


def write_table(path, head, rows, previous):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    keys = sorted(set(rows) | set(previous), key=lambda k: (-rows.get(k, 0), k))
    with open(path, "w") as f:
        for k in ("binary", "version", "commit", "file_bytes", "budget", "previous_budget",
                  "previous", "checksum"):
            f.write(f"# {k}\t{head.get(k, '-')}\n")
        f.write("module\tbytes\tprevious\tdelta\n")
        for k in keys:
            a, b = rows.get(k, 0), previous.get(k, 0)
            f.write(f"{k}\t{a}\t{b}\t{a - b:+d}\n")


def raw(map_path, bin_path, name, out, root):
    file_bytes = os.path.getsize(bin_path)
    rows = _size_map.summarize(map_path, file_bytes, _size_map.linkedit_bytes(bin_path))
    commit = os.environ.get("MARSPOT_BENCH_COMMIT") or "-"
    head = {"binary": name, "version": product_version(root), "commit": commit,
            "file_bytes": file_bytes}
    write_table(out, head, rows, {})


def set_budget(name, budget, raw_path, root):
    head, rows = read_table(raw_path)
    if head.get("binary") != name:
        raise SystemExit(f"{raw_path} is a table for {head.get('binary')!r}, not {name}")
    minor = minor_of(head["version"])
    budgets = load(root)
    if budget < int(head["file_bytes"]):
        return [f"{name} {minor}: budget {budget} is under the measured {head['file_bytes']}"]
    # the budget being replaced comes from the table on disk it replaces,
    # whose checksum covers it: an edited json cannot feed a raise back in
    prev_minor = _table_minor(root, minor, name)
    previous = {}
    head["previous_budget"] = "none"
    if prev_minor:
        prev_head, previous = read_table(table_path(root, prev_minor, name))
        if prev_head.get("checksum") != checksum(prev_head, previous):
            return [f"{name} {prev_minor}: the table being replaced was edited since `set` wrote it"]
        head["previous_budget"] = prev_head.get("budget", "none")
        head["previous"] = f"{prev_minor} {prev_head.get('file_bytes')}"
    refused = _check_raise(root, minor, name, {"budget": budget, "measured": int(head["file_bytes"])},
                           head["previous_budget"])
    if refused:
        return refused
    head["budget"] = budget
    head["checksum"] = checksum({k: str(v) for k, v in head.items()}, rows)
    budgets.setdefault(minor, {})[name] = {"budget": budget, "measured": int(head["file_bytes"])}
    # everything check() would say about this binary is said before the tree is touched
    with tempfile.TemporaryDirectory() as stage:
        copy_budgets(root, stage)
        _write_budget(stage, minor, name, head, rows, previous, budgets)
        refused = [p for p in check(stage) if p.startswith(f"{name} ")]
    if refused:
        return refused
    _write_budget(root, minor, name, head, rows, previous, budgets)
    return check(root)


def _write_budget(root, minor, name, head, rows, previous, budgets):
    write_table(table_path(root, minor, name), head, rows, previous)
    with open(os.path.join(root, BUDGET_FILE), "w") as f:
        json.dump(budgets, f, indent=2)
        f.write("\n")


def copy_budgets(src_root, dst_root):
    """Give a throwaway gate root the budgets of a tree: the size rows read them from where they run."""
    import shutil
    if os.path.isdir(os.path.join(src_root, TABLE_DIR)):
        shutil.copytree(os.path.join(src_root, TABLE_DIR), os.path.join(dst_root, TABLE_DIR))
    for f in ("Cargo.toml", BUDGET_FILE):
        os.makedirs(os.path.dirname(os.path.join(dst_root, f)) or dst_root, exist_ok=True)
        shutil.copy(os.path.join(src_root, f), os.path.join(dst_root, f))


def add_rows(cur_dir, root, row, samples):
    """The size rows of the bench gate.  A budget set the tables do not
    back is refused: every size row fails and says why."""
    problems = check(root)
    budgets = load(root)
    in_force = minor_in_force(budgets, minor_of(product_version(root)))
    entries = budgets.get(in_force, {}) if in_force else {}
    for p in problems:
        print(f"size budget refused: {p}")
    for name in BINARIES:
        xs = samples(f"size-{name}.txt", int)
        limit = entries.get(name, {}).get("budget", 0)
        # a budget with no reading is a check that did not run, not a pass
        r = row(f"size {name}", xs[0] if xs else None, "bytes", limit, True, trials=xs,
                stat="exact", host=None if xs else {"invalid": f"no size reading for {name}: not built?"})
        if problems:
            r.update(verdict="fail", note=f"budget refused: {problems[0]}")


def shell_prod_lines(root):
    """Lines of L1 production code: test files and trailing #[cfg(test)] blocks left out."""
    total = 0
    for d, _, files in os.walk(os.path.join(root, "src", "bin", "marspot-shell")):
        if "tests" in d[len(root):].split(os.sep):
            continue
        for fn in files:
            if not fn.endswith(".rs") or fn == "tests.rs" or fn.endswith("_tests.rs"):
                continue
            for line in open(os.path.join(d, fn), errors="replace"):
                if line.startswith("#[cfg(test)]"):
                    break
                total += 1
    return total


def append_history(record, hist_dir):
    """One line per run with any size reading: ts, commit, the sizes, L1 production lines."""
    sizes = {r["metric"][5:]: r.get("value") for r in record.get("rows", [])
             if r["metric"].startswith("size ")}
    if not sizes:
        return
    path = os.path.join(hist_dir, HISTORY_FILE)
    lines = _history_lines(path)
    vals = [record.get("ts"), record.get("commit")] + [sizes.get(b) for b in BINARIES]
    vals.append(record.get("shell_prod_lines"))
    lines.append("\t".join("" if v is None else str(v) for v in vals))
    os.makedirs(hist_dir, exist_ok=True)
    with open(path, "w") as f:
        f.write("\t".join(HISTORY_COLUMNS) + "\n" + "\n".join(lines[-HISTORY_KEEP:]) + "\n")


def _history_lines(path):
    """The kept lines, re-laid under HISTORY_COLUMNS when the file has other columns."""
    if not os.path.exists(path):
        return []
    # an empty file (a write cut short) has no header and no lines
    head, *lines = open(path).read().splitlines() or [""]
    cols = head.split("\t")
    if cols == list(HISTORY_COLUMNS):
        return lines
    return ["\t".join(dict(zip(cols, line.split("\t"))).get(c, "") for c in HISTORY_COLUMNS)
            for line in lines]


def main(argv):
    cmd = argv[1] if len(argv) > 1 else ""
    if cmd == "binaries":
        print(" ".join(BINARIES))
    elif cmd == "check":
        problems = check(argv[2] if len(argv) > 2 else ROOT)
        for p in problems:
            print(f"size budget refused: {p}")
        print("size budgets: " + ("REFUSED" if problems else "every budget has its table"))
        return 1 if problems else 0
    elif cmd == "raw" and len(argv) in (6, 7):
        raw(argv[2], argv[3], argv[4], argv[5], argv[6] if len(argv) > 6 else ROOT)
    elif cmd == "set" and len(argv) in (5, 6):
        problems = set_budget(argv[2], int(argv[3]), argv[4], argv[5] if len(argv) > 5 else ROOT)
        for p in problems:
            print(f"size budget refused: {p}")
        return 1 if problems else 0
    elif cmd == "--self-test":
        import _size_budget_test
        return _size_budget_test.run()
    else:
        print(__doc__, file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
