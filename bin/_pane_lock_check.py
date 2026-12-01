#!/usr/bin/env python3
"""_pane_lock_check.py — the busy card over a pane, measured in window
buffers as bin/_surface-png.py writes them (RGB, no filter).

  card OUT.json LOCKED.png... -- AFTER.png...
      LOCKED are buffers drawn while the pane was locked (or showed a
      failure), AFTER ones drawn once the card was down.  The card is
      where the first locked buffer differs from the first after one in
      one colour, the card's: the biggest block of it.  It must be a
      sizeable block centred across the window (the pane fills it), in
      every locked buffer opaque (its inner part, a tenth in from each
      edge, mostly that one colour, and where the pane's own glyphs
      stand under it the card's colour, not the glyphs'), and in no
      after buffer.  Its colour and place go to OUT.json.
  gone BOX.json IMAGE.png...
      none of IMAGE shows the card BOX.json describes.

Prints one line per buffer and a last line `ok ...`; exits 1 on a
failure.  Every second pixel is read each way."""
import json
import struct
import sys
import zlib
from collections import Counter

STEP = 2
DIFF = 24
# the card's colour is a few steps off a dark terminal's: changed
# pixels are told by a smaller difference than glyphs
CHANGED = 8
NEAR = 4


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
    return w, h, [raw[y * stride + 1:(y + 1) * stride] for y in range(h)]


def px(img, x, y):
    r = img[2][y]
    return (r[3 * x], r[3 * x + 1], r[3 * x + 2])


def near(a, b, d=NEAR):
    return max(abs(a[0] - b[0]), abs(a[1] - b[1]), abs(a[2] - b[2])) <= d


def run_around(counts, peak, gap=12):
    """The run of indices around `peak` whose counts are at least 40% of
    its, across gaps of up to `gap` indices: a line of the card's text
    covers most of its colour along a few rows."""
    floor = counts[peak] * 0.4
    lo = hi = peak
    while True:
        nxt = [i for i in range(lo - 1, max(-1, lo - 1 - gap), -1) if counts[i] >= floor]
        if not nxt:
            break
        lo = nxt[0]
    while True:
        nxt = [i for i in range(hi + 1, min(len(counts), hi + 1 + gap)) if counts[i] >= floor]
        if not nxt:
            break
        hi = nxt[0]
    return lo, hi


def inner(box):
    x0, x1, y0, y1 = box
    dx, dy = (x1 - x0) // 10, (y1 - y0) // 10
    return x0 + dx, x1 - dx, y0 + dy, y1 - dy


def share(img, box, colour):
    x0, x1, y0, y1 = inner(box)
    pts = [(x, y) for y in range(y0, y1, STEP) for x in range(x0, x1, STEP)]
    return sum(near(px(img, x, y), colour) for x, y in pts) / max(1, len(pts))


def find(locked, after):
    w, h = locked[0], locked[1]
    if (after[0], after[1]) != (w, h):
        sys.exit("FAIL: the locked and after buffers differ in size")
    changed = [(x, y) for y in range(0, h, STEP) for x in range(0, w, STEP)
               if not near(px(locked, x, y), px(after, x, y), CHANGED)]
    if not changed:
        sys.exit("FAIL: the locked buffer is the after one: no card")
    # not the terminal's own background, which a pane held blank under
    # the card shows where the after buffer has glyphs
    grounds = [Counter(px(img, x, y) for y in range(0, h, 4 * STEP) for x in range(0, w, 4 * STEP)).most_common(1)[0][0]
               for img in (locked, after)]
    tally = Counter(c for c in (px(locked, x, y) for x, y in changed) if not any(near(c, g) for g in grounds))
    if not tally:
        sys.exit("FAIL: nothing but the background changed: no card")
    colour = tally.most_common(1)[0][0]
    # counted per sampled row and column
    rows, cols = [0] * (h // STEP + 1), [0] * (w // STEP + 1)
    hits = [(x // STEP, y // STEP) for x, y in changed if near(px(locked, x, y), colour)]
    for _, y in hits:
        rows[y] += 1
    y0, y1 = run_around(rows, max(range(len(rows)), key=lambda y: rows[y]))
    for x, y in hits:
        if y0 <= y <= y1:
            cols[x] += 1
    x0, x1 = run_around(cols, max(range(len(cols)), key=lambda x: cols[x]))
    return colour, (x0 * STEP, (x1 + 1) * STEP, y0 * STEP, (y1 + 1) * STEP)


def opaque(locked, after, box, colour):
    """Where the after buffer has glyphs under the card, the share of them
    the locked buffer shows in the card's colour; None with too few."""
    x0, x1, y0, y1 = inner(box)
    pts = [(x, y) for y in range(y0, y1, STEP) for x in range(x0, x1, STEP)]
    ground = Counter(px(after, x, y) for x, y in pts).most_common(1)[0][0]
    glyphs = [(x, y) for x, y in pts if not near(px(after, x, y), ground, DIFF)]
    if len(glyphs) < 50:
        return None
    return sum(near(px(locked, x, y), colour) for x, y in glyphs) / len(glyphs)


def card(out, paths):
    cut = paths.index("--")
    locked, after = [load(p) for p in paths[:cut]], [load(p) for p in paths[cut + 1:]]
    if not locked or not after:
        sys.exit("FAIL: want locked and after buffers")
    colour, box = find(locked[0], after[0])
    w, h = locked[0][0], locked[0][1]
    x0, x1, y0, y1 = box
    bad = []
    print("card colour=#%02x%02x%02x box=%d..%d x %d..%d in %dx%d" % (*colour, x0, x1, y0, y1, w, h))
    if x1 - x0 < w * 0.12 or y1 - y0 < h * 0.08:
        bad.append("the card is %dx%d, too small to be one" % (x1 - x0, y1 - y0))
    centre = (x0 + x1) / 2
    if abs(centre - w / 2) > w * 0.15:
        bad.append("the card's centre x=%d is not across the middle of the pane" % centre)
    for p, img in zip(paths[:cut], locked):
        s = share(img, box, colour)
        print("  locked %s: card colour %.0f%%" % (p.rsplit("/", 1)[-1], s * 100))
        if s < 0.55:
            bad.append("%s shows no opaque card (%.0f%%)" % (p, s * 100))
    for p, img in zip(paths[cut + 1:], after):
        s = share(img, box, colour)
        print("  after %s: card colour %.0f%%" % (p.rsplit("/", 1)[-1], s * 100))
        if s > 0.2:
            bad.append("%s still shows the card (%.0f%%)" % (p, s * 100))
    o = opaque(locked[0], after[0], box, colour)
    print("  glyphs under the card in its colour: %s" % ("n/a" if o is None else "%.0f%%" % (o * 100)))
    if o is not None and o < 0.4:
        bad.append("the pane's glyphs read through the card (%.0f%% covered)" % (o * 100))
    json.dump({"colour": colour, "box": box}, open(out, "w"))
    return bad


def gone(path, paths):
    spec = json.load(open(path))
    colour, box, bad = tuple(spec["colour"]), spec["box"], []
    for p in paths:
        s = share(load(p), box, colour)
        print("  %s: card colour %.0f%%" % (p.rsplit("/", 1)[-1], s * 100))
        if s > 0.2:
            bad.append("%s shows the card (%.0f%%)" % (p, s * 100))
    return bad


if __name__ == "__main__":
    args = sys.argv[1:]
    if args[:1] == ["card"] and len(args) >= 5:
        bad = card(args[1], args[2:])
    elif args[:1] == ["gone"] and len(args) >= 3:
        bad = gone(args[1], args[2:])
    else:
        sys.exit(__doc__)
    print("FAIL " + "; ".join(bad) if bad else "ok")
    sys.exit(1 if bad else 0)
