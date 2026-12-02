#!/usr/bin/env python3
"""Turn recorded login screens into the login detector's fixtures.

    bin/_login_fixtures.py <step-dir> <out-file>

<step-dir> holds one step of a recording: frame-NNNN-*.txt files, each a
`# time=...` header line and then the pane's screen text, already masked
once by the recorder.  This pass masks again, more broadly, so nothing in
a fixture names a person, an account, a machine or a live credential:

- e-mail addresses (and the recorder's `[masked:email]@domain`) become
  user@example.com
- UUIDs become [masked]
- query values of code, state, client_id, user_code, code_challenge,
  token-like keys become [masked]
- any run of 32 or more [A-Za-z0-9_-] becomes [masked]
- home and temporary paths become /Users/user and /tmp/login-rec

Frame headers (the time of day) are dropped, trailing blanks are cut,
and a frame equal to the one before it after masking is left out.  The
frames are written as `=== NN` sections in recorded order.
"""
import glob
import os
import re
import sys

SECRET_KEYS = r"(?:code|state|client_id|user_code|code_challenge|device_code|access_token|refresh_token|id_token|token|session_id)"

RULES = [
    (re.compile(r"\[masked:email\]@[A-Za-z0-9.-]+"), "user@example.com"),
    (re.compile(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+"), "user@example.com"),
    (re.compile(r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}"), "[masked]"),
    (re.compile(r"([?&]" + SECRET_KEYS + r"=)(?!\[masked)(?!true\b)[^&\s]+"), r"\1[masked]"),
    (re.compile(r"(?:/private)?/var/folders/[^\s/]+/[^\s/]+/T//?"), "/tmp/"),
    (re.compile(r"marspot-login-rec\.[A-Za-z0-9]+"), "login-rec"),
    (re.compile(r"/Users/[^\s/]+"), "/Users/user"),
    (re.compile(r"\[masked:[a-z-]+:\d+\]"), "[masked]"),
    (re.compile(r"(?<![A-Za-z0-9_\[-])[A-Za-z0-9_-]{32,}"), "[masked]"),
]


def mask(text):
    for pat, repl in RULES:
        text = pat.sub(repl, text)
    return text


def frame_text(path):
    with open(path, encoding="utf-8") as f:
        lines = f.read().split("\n")
    if lines and lines[0].startswith("# time="):
        lines = lines[1:]
    lines = [l.rstrip() for l in lines]
    while lines and not lines[-1]:
        lines.pop()
    while lines and not lines[0]:
        lines.pop(0)
    return mask("\n".join(lines))


def main():
    step, out = sys.argv[1], sys.argv[2]
    frames = sorted(glob.glob(os.path.join(step, "frame-*.txt")))
    if not frames:
        sys.exit(f"no frames in {step}")
    kept, last = [], None
    for path in frames:
        text = frame_text(path)
        if text != last:
            kept.append(text)
        last = text
    with open(out, "w", encoding="utf-8") as f:
        for i, text in enumerate(kept, 1):
            f.write(f"=== {i:02}\n{text}\n")
    print(f"{out}: {len(frames)} frames read, {len(kept)} written")


main()
