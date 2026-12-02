#!/usr/bin/env bash
# bin/_ci-paths.sh <base commit> <extended regex> — print `run=true` when a
# file changed between <base> and HEAD matches the regex, else `run=false`.
# A base that is empty, all zeros (a new branch) or not in this clone
# gives `run=true`: with nothing to compare, the job runs.
set -uo pipefail
base=${1:-} re=$2
if [[ -z $base || $base =~ ^0+$ ]] || ! git cat-file -e "$base^{commit}" 2>/dev/null; then
  echo run=true
  exit 0
fi
if git diff --name-only "$base" HEAD | grep -Eq "$re"; then
  echo run=true
else
  echo run=false
fi
