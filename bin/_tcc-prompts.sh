#!/bin/bash
# bin/_tcc-prompts.sh FILE START END PATH_PREFIX — the system permission
# requests tccd handled for one copy of the app, and which of them it
# decided to ask the user about, read from a live capture of tccd's log:
# FILE, and the answers START and END of `bin/_tcc-stream.sh start` and
# `end`, which made it.
#
# A request is the app's when its attribution names a process running
# from under PATH_PREFIX, as the responsible process or the requesting
# one: a pane's shell asking for a folder is attributed to the app that
# launched it.  The path, not the bundle id, because other copies of the
# app with the same id may be running on the host at the same time.
#
# Each request is one of:
#   prompt  tccd logged AUTHREQ_PROMPTING: it decided to ask.  This is the
#           decision, not the dialog: on a host whose prompt windows are
#           stuck behind older unanswered ones no window appears, and the
#           count is still right
#   stored  answered without asking from a decision the login user's TCC
#           database holds (authReason 2 user consent, 3 user set, 4
#           system set, 6 MDM, 7 override): a Mac without that decision
#           might have asked
#   policy  answered without asking by something the same on every Mac
#           (no record and only a preflight, service policy, entitlement)
#
# Prints one line per request that is not policy ("prompt|stored <time>
# <service> ...") and last "requests=N prompts=P stored=S witness=R", R the
# requests of every process.
# Exit 0 when the capture has every request; 2, with why, when it cannot
# see: a witness request of the capture is not in it whole, the stream
# reported a loss, a request does not say whose it is (its attribution lost
# or redacted), or one of the app's lacks its result.
set -uo pipefail
usage="usage: $0 FILE START END PATH_PREFIX"
exec /usr/bin/python3 "$(dirname "$0")/_e2e_tcc.py" prompts "${1:?$usage}" "${2:?$usage}" "${3:?$usage}" "${4:?$usage}"
