# shellcheck shell=bash
# bin/_entry-shell.sh — the pane shell a session's registry entry names.
#
# A session writes its entry.toml when it binds its socket, before its
# shell starts, with shell_child_pid = 0 for "no shell yet", and names
# the shell once it runs (up to the trampoline's deadline later).  0 is
# no process: kill(2) takes it for the caller's own process group, so
# `kill -0 0` succeeds and `kill -KILL 0` ends the caller.  1 is launchd.
# Only a pid above 1 is a pane shell.  Every script reads shell_child_pid
# through these two functions and nowhere else.

# entry_shell_pid ENTRY: the shell's pid, or nothing while there is none
entry_shell_pid() {
  local s
  s=$(sed -n 's/^shell_child_pid = \([0-9][0-9]*\)$/\1/p' "$1" 2>/dev/null)
  if [[ -n $s ]] && (( 10#$s > 1 )); then echo "$((10#$s))"; fi
  return 0
}

# wait_entry_shell_pid ENTRY SECS: entry_shell_pid once the session has
# a shell, waiting up to SECS for it; nothing and status 1 when it has
# none by then
wait_entry_shell_pid() {
  local i s
  for (( i = 0; i <= $2 * 10; i++ )); do
    s=$(entry_shell_pid "$1")
    if [[ -n $s ]]; then echo "$s"; return 0; fi
    sleep 0.1
  done
  return 1
}
