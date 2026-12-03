#!/bin/bash
# _as-claude.sh <script.py> [args]: run a Python stand-in under the name
# `claude` from its first moment, in this process.
#
# marspot reads a process's arguments again only when its program name
# changes. A stand-in that renamed itself by starting the same Python
# once more kept the name it was first read under, whenever that read
# fell in between; from bash to Python the program name does change.
# The image itself is started: a launcher such as macOS's python3 goes
# on to it under its own name.
image="$(python3 -c 'import os, subprocess; print(subprocess.run(["ps", "-o", "comm=", "-p", str(os.getpid())], capture_output=True, text=True).stdout.strip())')"
[[ -x "$image" ]] || { echo "_as-claude.sh: no Python image: '$image'" >&2; exit 1; }
exec -a claude "$image" "$@"
