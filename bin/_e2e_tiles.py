# bin/_e2e_tiles.py — the Dock's kept and recent tiles as `defaults read
# com.apple.dock persistent-apps` / `recent-apps` print them, for the checks
# that read them (bin/_e2e-suite-clean.py, bin/_run-leftovers.py).
import re, urllib.parse


def strip(p):
    return p[len("/private"):] if p.startswith("/private/") else p


def tile_entries(text):
    """the Dock's tiles as [path, bundle id, label]"""
    out = []
    for chunk in text.split('"tile-data"')[1:]:
        f = []
        for k in ("_CFURLString", "bundle-identifier", "file-label"):
            m = re.search(r'"%s" = (?:"((?:[^"\\]|\\.)*)"|([^;\s]*));' % k, chunk)
            f.append((m.group(1) or m.group(2) or "") if m else "")
        if f[0].startswith("file://"):
            f[0] = strip(urllib.parse.unquote(f[0][len("file://"):]))
        out.append(f)
    return out


def ident(e):
    return e[0] or e[1] or "label " + e[2]
