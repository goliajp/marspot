#!/usr/bin/env python3
"""_surface-lit.py <iosurface id>...: how much of each global IOSurface
is painted.  One line per surface: its size, the share of sampled pixels
that are not pure black, and how many colours the samples hold.  Exits 1
when a surface is unreadable, or is a black rectangle: a dark theme
paints most of a window black too, so what tells them apart is that
some of it is lit, in more than a handful of colours.  Standard library only."""
import ctypes
import sys

io = ctypes.CDLL("/System/Library/Frameworks/IOSurface.framework/IOSurface")
cf = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
io.IOSurfaceLookup.restype = ctypes.c_void_p
io.IOSurfaceLookup.argtypes = [ctypes.c_uint32]
io.IOSurfaceLock.argtypes = io.IOSurfaceUnlock.argtypes = [ctypes.c_void_p, ctypes.c_uint32, ctypes.c_void_p]
for f in (io.IOSurfaceGetWidth, io.IOSurfaceGetHeight, io.IOSurfaceGetBytesPerRow):
    f.restype, f.argtypes = ctypes.c_size_t, [ctypes.c_void_p]
io.IOSurfaceGetBaseAddress.restype = ctypes.c_void_p
io.IOSurfaceGetBaseAddress.argtypes = [ctypes.c_void_p]
cf.CFRelease.argtypes = [ctypes.c_void_p]
READ_ONLY = 1
STEP = 3  # every third pixel of every third row


def lit(sid):
    s = io.IOSurfaceLookup(sid)
    if not s:
        return None
    if io.IOSurfaceLock(s, READ_ONLY, None) != 0:
        cf.CFRelease(s)
        return None
    w, h, bpr = io.IOSurfaceGetWidth(s), io.IOSurfaceGetHeight(s), io.IOSurfaceGetBytesPerRow(s)
    raw = ctypes.string_at(io.IOSurfaceGetBaseAddress(s), bpr * h)
    io.IOSurfaceUnlock(s, READ_ONLY, None)
    cf.CFRelease(s)
    seen, painted, colours = 0, 0, set()
    for y in range(0, h, STEP):
        row = raw[y * bpr:y * bpr + w * 4]
        for x in range(0, w * 4, STEP * 4):
            bgr = row[x:x + 3]
            seen += 1
            painted += bgr != b"\0\0\0"
            colours.add(bgr)
    return w, h, painted / max(seen, 1), len(colours)


bad = False
for arg in sys.argv[1:]:
    r = lit(int(arg))
    if r is None:
        print("surface %s: unreadable" % arg)
        bad = True
        continue
    w, h, share, n = r
    print("surface %s: %dx%d painted=%.3f colours=%d" % (arg, w, h, share, n))
    bad |= share < 0.02 or n < 8
sys.exit(1 if bad else 0)
