#!/usr/bin/env bash
# bin/_ci-paths.sh <ref> <base commit> <extended regex> — print `run=true`
# when a file changed between <base> and HEAD matches the regex, else
# `run=false`.
# On develop, master and tags (<ref> refs/heads/develop, refs/heads/master,
# refs/tags/*) it always prints `run=true`: what lands there is checked
# whole, whatever a push to it changed.  A base that is empty, all zeros
# (a new branch) or not in this clone also gives `run=true`: with nothing
# to compare, the job runs.
set -uo pipefail
ref=${1:-} base=${2:-} re=$3
case $ref in
  refs/heads/develop | refs/heads/master | refs/tags/*)
    echo run=true
    exit 0
    ;;
esac
if [[ -z $base || $base =~ ^0+$ ]] || ! git cat-file -e "$base^{commit}" 2>/dev/null; then
  echo run=true
  exit 0
fi
if git diff --name-only "$base" HEAD | grep -Eq "$re"; then
  echo run=true
else
  echo run=false
fi
