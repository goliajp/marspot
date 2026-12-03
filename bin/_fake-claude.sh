#!/bin/bash
# the claude of _fake-helper-agent.py, for a suite to link as `claude`.
# What reads a Claude session's record takes only a program called
# claude for one, so a task that registers a session runs under that name.
here="$(cd "$(dirname "$(readlink "$0")")" && pwd)"
export FAKE_AGENT=claude
case "$*" in
  *FAKE-TOKENS* | *FAKE-MODEL=*) exec "$here/_as-claude.sh" "$here/_fake-helper-agent.py" "$@" ;;
esac
exec python3 "$here/_fake-helper-agent.py" "$@"
