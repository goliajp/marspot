"""bin/_test-run-pids.py ENTRY — the pids of this user's processes whose
environment holds ENTRY (NAME=value) as a whole entry, and of every
process under them, one per line.

macOS ps -E prints no environment on macOS 26, so it is read as the
kernel keeps it: KERN_PROCARGS2 is argc, the executable path, the
arguments and then the environment, each NUL-terminated.  An argument
that looks like the entry is not counted.  On Linux, /proc/PID/environ.
A process whose environment cannot be read (another user's, or an
Apple-signed program on macOS) is not a root.
"""
import ctypes
import ctypes.util
import os
import struct
import subprocess
import sys

CTL_KERN, KERN_ARGMAX, KERN_PROCARGS2 = 1, 8, 49


def darwin_env(libc, pid, size):
    mib = (ctypes.c_int * 3)(CTL_KERN, KERN_PROCARGS2, pid)
    buf = ctypes.create_string_buffer(size)
    n = ctypes.c_size_t(size)
    if libc.sysctl(mib, 3, buf, ctypes.byref(n), None, 0) != 0 or n.value < 4:
        return []
    raw = buf.raw[: n.value]
    argc = struct.unpack_from("i", raw)[0]
    rest = raw[4:]
    # the executable path, then NUL padding up to the first argument
    end = rest.find(b"\0")
    if end < 0:
        return []
    i = end
    while i < len(rest) and rest[i] == 0:
        i += 1
    parts = rest[i:].split(b"\0")
    return parts[argc:]


def darwin_pids(entry):
    libc = ctypes.CDLL(ctypes.util.find_library("c"), use_errno=True)
    argmax = ctypes.c_int(0)
    mib = (ctypes.c_int * 2)(CTL_KERN, KERN_ARGMAX)
    n = ctypes.c_size_t(ctypes.sizeof(argmax))
    libc.sysctl(mib, 2, ctypes.byref(argmax), ctypes.byref(n), None, 0)
    count = libc.proc_listallpids(None, 0)
    pids = (ctypes.c_int * (count + 64))()
    count = libc.proc_listallpids(pids, ctypes.sizeof(pids))
    for pid in pids[:count]:
        if pid > 1 and entry in darwin_env(libc, pid, argmax.value):
            yield pid


def linux_pids(entry):
    for d in os.listdir("/proc"):
        if not d.isdigit():
            continue
        try:
            with open(f"/proc/{d}/environ", "rb") as f:
                env = f.read().split(b"\0")
        except OSError:
            continue
        if entry in env:
            yield int(d)


def with_descendants(roots):
    """The roots and every process under them.  macOS keeps the
    environment of an Apple-signed program (python3, zsh, sleep) from
    other processes, so such a child of a marked process is found by
    its parent instead."""
    out = subprocess.run(["ps", "-ax", "-o", "pid=,ppid="], capture_output=True, text=True, check=True).stdout
    children = {}
    for line in out.splitlines():
        pid, ppid = (int(x) for x in line.split())
        children.setdefault(ppid, []).append(pid)
    seen, todo = set(), list(roots)
    while todo:
        pid = todo.pop()
        if pid not in seen:
            seen.add(pid)
            todo.extend(children.get(pid, []))
    return seen


def main():
    entry = sys.argv[1].encode()
    found = set(darwin_pids(entry) if sys.platform == "darwin" else linux_pids(entry))
    found.discard(os.getpid())
    found.discard(os.getppid())
    for pid in sorted(with_descendants(found) - {os.getpid(), os.getppid()}):
        print(pid)


main()
