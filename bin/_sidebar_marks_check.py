#!/usr/bin/env python3
"""_sidebar_marks_check.py <png> <scale> <kinds>: the marks beside the
sidebar's rows, measured from a window buffer as bin/_surface-png.py
writes it (RGB, no filter).

Every run of coloured pixels in the column left of the rows' names is
one mark; marks with one centre are one row's.  A row's marks are a
filled dot, a ring with a clear hole (a pane not shown), or a filled
dot inside a wider ring (a kept pane whose agent does not run).  The
rows, top to bottom, must be `kinds` (comma separated: dot, hollow,
kept), the sizes those of `spec::chrome` at `scale`, and the kept
pane's ring told apart from the hollow dot's by colour and by size.
Prints one line per row and a last line `ok ...` or `FAIL ...`."""
import struct
import sys
import zlib

# spec::chrome, in points: the dot, the hollow dot and the ring's width
DOT, HOLLOW, RING, PAD_X = 4.0, 6.0, 1.0, 6.0
KEPT = HOLLOW + 4 * RING
# a pixel this far from grey is part of a mark; the selected row's fill
# is a tint short of it
SAT = 60


def load(path):
    data = open(path, "rb").read()
    assert data[:8] == b"\x89PNG\r\n\x1a\n", "not a png"
    pos, idat, w, h = 8, b"", 0, 0
    while pos < len(data):
        n, kind = struct.unpack(">I4s", data[pos:pos + 8])
        body = data[pos + 8:pos + 8 + n]
        if kind == b"IHDR":
            w, h, depth, color = struct.unpack(">IIBB", body[:10])
            assert (depth, color) == (8, 2), "an RGB png of 8 bits"
        elif kind == b"IDAT":
            idat += body
        pos += 12 + n
    raw = zlib.decompress(idat)
    stride = 1 + 3 * w
    rows = []
    for y in range(h):
        line = raw[y * stride:(y + 1) * stride]
        assert line[0] == 0, "a png with no row filter"
        rows.append(line[1:])
    return w, h, rows


def components(w, h, rows, x_max):
    lit = set()
    for y in range(h):
        r = rows[y]
        for x in range(min(x_max, w)):
            p = r[3 * x:3 * x + 3]
            if max(p) - min(p) > SAT:
                lit.add((x, y))
    seen, out = set(), []
    for start in sorted(lit, key=lambda q: (q[1], q[0])):
        if start in seen:
            continue
        stack, comp = [start], []
        seen.add(start)
        while stack:
            x, y = stack.pop()
            comp.append((x, y))
            for dx in (-1, 0, 1):
                for dy in (-1, 0, 1):
                    q = (x + dx, y + dy)
                    if q in lit and q not in seen:
                        seen.add(q)
                        stack.append(q)
        out.append(comp)
    return out, lit


def describe(comp, lit, rows):
    xs, ys = [p[0] for p in comp], [p[1] for p in comp]
    x0, x1, y0, y1 = min(xs), max(xs), min(ys), max(ys)
    cx, cy = (x0 + x1) // 2, (y0 + y1) // 2
    sats = []
    for x, y in comp:
        p = rows[y][3 * x:3 * x + 3]
        sats.append((max(p) - min(p), tuple(p)))
    top = max(s for s, _ in sats)
    strong = [p for s, p in sats if s >= 0.7 * top]
    color = tuple(round(sum(c[i] for c in strong) / len(strong)) for i in range(3))
    # the ring's width: lit pixels from its left edge along its middle row
    width = 0
    while (x0 + width, cy) in lit and width <= x1 - x0:
        width += 1
    return {
        "x": x0, "y": y0, "w": x1 - x0 + 1, "h": y1 - y0 + 1,
        "centre": ((x0 + x1) / 2, (y0 + y1) / 2),
        "hole": (cx, cy) not in set(comp), "color": color, "band": width, "n": len(comp),
    }


def near(a, want, unit):
    # a fractional edge spreads a mark by up to a pixel on each side
    return abs(a - want * unit) <= 2


def kind_of(marks, unit):
    """dot, hollow, kept, or None; outermost mark first."""
    marks = sorted(marks, key=lambda m: -m["w"])
    if len(marks) == 1:
        m = marks[0]
        if not m["hole"] and near(m["w"], DOT, unit) and near(m["h"], DOT, unit):
            return "dot"
        if m["hole"] and near(m["w"], HOLLOW, unit) and near(m["h"], HOLLOW, unit):
            return "hollow"
    if len(marks) == 2:
        ring, dot = marks
        if ring["hole"] and near(ring["w"], KEPT, unit) and near(ring["h"], KEPT, unit) \
                and not dot["hole"] and near(dot["w"], DOT, unit):
            return "kept"
    return None


def main():
    path, scale, kinds = sys.argv[1], float(sys.argv[2]), sys.argv[3].split(",")
    # a point of the interface is two window units (ui::px_per_pt)
    unit = 2 * scale
    w, h, rows = load(path)
    # the names start past the dot and its gap; the kept ring ends at
    # PAD_X + DOT / 2 + KEPT / 2
    x_max = int((PAD_X + DOT / 2 + KEPT / 2 + 1) * unit) + 1
    comps, lit = components(w, h, rows, x_max)
    marks = [describe(c, lit, rows) for c in comps if len(c) >= unit * unit]
    groups = []
    for m in sorted(marks, key=lambda m: m["centre"][1]):
        for g in groups:
            c = g[0]["centre"]
            if abs(c[0] - m["centre"][0]) <= 2 and abs(c[1] - m["centre"][1]) <= 2:
                g.append(m)
                break
        else:
            groups.append([m])
    seen = []
    rings = {}
    for i, g in enumerate(groups):
        k = kind_of(g, unit)
        seen.append(k or "?")
        outer = max(g, key=lambda m: m["w"])
        if k in ("hollow", "kept"):
            rings[k] = outer
        parts = "; ".join(f"{m['w']}x{m['h']} at {m['x']},{m['y']} hole={int(m['hole'])} band={m['band']} rgb={m['color']}"
                          for m in sorted(g, key=lambda m: -m["w"]))
        print(f"row {i}: {k or '?'}: {parts}")
    if seen != kinds:
        print(f"FAIL rows read {','.join(seen)}, want {','.join(kinds)} (surface {w}x{h}, column x<{x_max})")
        return 1
    if "kept" in rings and "hollow" in rings:
        a, b = rings["kept"], rings["hollow"]
        dist = sum(abs(a["color"][i] - b["color"][i]) for i in range(3))
        grow = a["w"] - b["w"]
        ok = dist >= 60 and grow >= 2 * RING * unit
        print(f"{'ok' if ok else 'FAIL'} {scale:g}x: kept ring {a['w']}px wide band {a['band']} rgb {a['color']}; "
              f"hollow ring {b['w']}px wide band {b['band']} rgb {b['color']}; colour distance {dist}, {grow}px wider")
        return 0 if ok else 1
    print(f"ok {scale:g}x: rows {','.join(seen)}")
    return 0


sys.exit(main())
