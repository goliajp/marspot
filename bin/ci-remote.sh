#!/usr/bin/env bash
# bin/ci-remote.sh — run what .github/workflows/ci.yml runs, before a push.
#
# The macOS job runs on marspot_host test, the Linux one on lx64, at the
# same time.
# On a pass it records the tree it checked in <git common dir>/ci-pass/, and the
# pre-push hook this script installs refuses to push a commit whose
# tree has no record.  A tree with uncommitted changes is checked but
# not recorded: what was checked would not be what gets pushed.
#
# Each job is stopped after CI_JOB_TIMEOUT seconds (default 3600), and
# Ctrl-C stops both on their hosts, not just the ssh clients here.
#
# Usage:
#   bin/ci-remote.sh          # check HEAD's tree
#   MAC=<host> LINUX=lx64 bin/ci-remote.sh
#   bin/ci-remote.sh --job mac|linux|web   # one job's steps, run on its host
#
# The Linux job here runs the web job's steps after its own, every time:
# ci.yml runs them as a separate job only when the web client or the
# remote clients' crates changed, but a local run checks the whole tree
# it records as passed.  So the Linux host needs what the web job needs:
# bun, a clang and llvm-ar that build for wasm32, the wasm32 and
# aarch64-linux-android targets, and the Android NDK (ANDROID_NDK_HOME,
# or the newest under $ANDROID_HOME/ndk).  The macOS job checks the
# remote clients' core for iOS (the aarch64-apple-ios target).

set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"

# The jobs themselves, run on the far side from the synced tree.
job_mac() {
  set -e
  cargo build --workspace --all-targets
  # the runner's cores, shared with the heavy jobs holding its lock now
  MARSPOT_TEST_JOBS="$(bin/_runner-jobs.sh)" bin/test.sh --no-fail-fast
  cargo clippy --workspace --all-targets -- -D warnings
  cargo clippy -p marspot-remote-client -p marspot-remote-proto --target aarch64-apple-ios -- -D warnings
  bin/lint-deps.sh
  cargo build --release --bins
  # global: the EXIT trap runs after this function's locals are gone
  BUNDLE_DIR="$(mktemp -d)"
  trap 'rm -rf "$BUNDLE_DIR"' EXIT
  bin/build-app-bundle.sh --out "$BUNDLE_DIR/Marspot.app"
  test -x "$BUNDLE_DIR/Marspot.app/Contents/MacOS/marspot-shell"
}

# The web client: type check, unit tests, the core checked and built
# for wasm32, and the page's size budget (apps/web/bin/build.sh); and the
# core checked for Android.
job_web() {
  set -e
  (cd apps/web && bun install --frozen-lockfile && bunx tsc -p tsconfig.json --noEmit && bun test)
  # ring's C parts need a clang that builds for wasm32
  CC_wasm32_unknown_unknown="${CC_wasm32_unknown_unknown:-clang}" \
    cargo clippy -p marspot-remote-client -p marspot-remote-proto --target wasm32-unknown-unknown -- -D warnings
  apps/web/bin/build.sh
  # and, for Android, the NDK's
  local ndk="${ANDROID_NDK_LATEST_HOME:-${ANDROID_NDK_HOME:-}}"
  [[ -n $ndk ]] || ndk="$(ls -d "${ANDROID_HOME:-/opt/android-sdk}"/ndk/* 2>/dev/null | sort -V | tail -1)"
  [[ -d $ndk ]] || { echo "no Android NDK (set ANDROID_NDK_HOME)" >&2; return 1; }
  local tc="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
  CC_aarch64_linux_android="$tc/aarch64-linux-android24-clang" AR_aarch64_linux_android="$tc/llvm-ar" \
    cargo clippy -p marspot-remote-client -p marspot-remote-proto --target aarch64-linux-android -- -D warnings
}

job_linux() {
  set -e
  # marspot-agent: the planner's closed-loop digest must read the same here
  local s=(-p marspot-term -p marspot-sys -p marspot-linkify -p marspot-agent)
  cargo build "${s[@]}" --all-targets
  # its share of the runner's cores, and the limits of a job that runs
  # at nice 19 beside the runner's other heavy jobs
  cargo nextest run "${s[@]}" --profile shared-runner \
    --test-threads "$(bin/_runner-jobs.sh)" --no-fail-fast
  cargo clippy "${s[@]}" --all-targets -- -D warnings
  job_web
}

if [[ ${1:-} == --job ]]; then
  cd "$ROOT"
  case "${2:-}" in
    mac) job_mac ;;
    linux) job_linux ;;
    web) job_web ;;
    *) echo "usage: bin/ci-remote.sh --job mac|linux|web" >&2; exit 2 ;;
  esac
  exit
fi

# This runs the workflow's steps on our machines, not on GitHub's
# images (an older macOS, an Ubuntu without zsh), so a pass here does
# not mean the runners pass.  Say so when the runners' last word on
# this branch was a failure.
if command -v gh >/dev/null; then
  branch="$(git -C "$ROOT" rev-parse --abbrev-ref HEAD)"
  last="$(cd "$ROOT" && gh run list --branch "$branch" --workflow ci --status completed --limit 1 \
    --json conclusion,databaseId,headSha --jq '.[0] | "\(.conclusion) \(.databaseId) \(.headSha[0:9])"' 2>/dev/null)" || last=""
  read -r verdict run sha <<<"$last"
  if [[ "${verdict:-}" == failure ]]; then
    echo "==> GitHub CI's last run on $branch FAILED (commit $sha): gh run view $run --log-failed" >&2
  fi
fi

# shellcheck source=/dev/null
source "$ROOT/bin/_lib.sh"
# CI_REMOTE_NAME gives a checkout a remote copy of its own, so that two
# checkouts do not wait for each other; the copy is a full build tree on
# both runners and is forgotten with `remote-sync <host> --name <it> --forget`
NAME="${CI_REMOTE_NAME:-ci-marspot}"
TIMEOUT="${CI_JOB_TIMEOUT:-3600}"
MAX_WAIT="${CI_MAX_WAIT:-3600}"
# picked before TIMEOUT starts, which counts only each job on its runner,
# after waiting up to MAX_WAIT for a runner with room, and the run stops
# when none had room: the suite's timed tests fail on one loaded to twice
# its cores (bin/_host.sh)
MAC="${MAC:-$(marspot_host test "$NAME" "$MAX_WAIT")}"
LINUX="${LINUX:-lx64}"
LOGS="$(mktemp -d)"
RUN_ID="$(date +%H%M%S)$$"
PIDF="/tmp/marspot-ci-$RUN_ID.pgid"

remote_sync() {
  local tool
  tool="$(command -v remote-sync || true)"
  [[ -n $tool ]] || tool="$HOME/workspace/goliajp/golia-claude-configs/bin/remote-sync"
  [[ -x $tool ]] || { echo "remote-sync not found" >&2; exit 1; }
  "$tool" "$@"
}

# The repository's own dir, shared by every worktree: in a worktree
# `.git` is a file, so hooks and records live in the common dir.
GIT_COMMON="$(cd "$ROOT" && git rev-parse --path-format=absolute --git-common-dir)"

install_hook() {
  local hook="$GIT_COMMON/hooks/pre-push"
  # an earlier version of this hook looked under the worktree's .git,
  # which is a file in a worktree; replace it
  [[ -f $hook ]] && grep -q 'ci-remote.sh' "$hook" && grep -q 'git-common-dir' "$hook" && return
  if [[ -e $hook ]] && ! grep -q 'installed by bin/ci-remote.sh' "$hook"; then
    echo "a pre-push hook exists and is not ours: $hook" >&2
    return
  fi
  mkdir -p "$GIT_COMMON/hooks"
  cat > "$hook" <<'HOOK'
#!/usr/bin/env bash
# installed by bin/ci-remote.sh: push only trees that passed it
common="$(git rev-parse --path-format=absolute --git-common-dir)"
while read -r _ local_sha _ _; do
  [[ $local_sha =~ ^0+$ ]] && continue
  tree="$(git rev-parse "$local_sha^{tree}")"
  if [[ ! -f "$common/ci-pass/$tree" ]]; then
    echo "pre-push: $local_sha (tree $tree) has not passed bin/ci-remote.sh" >&2
    exit 1
  fi
done
HOOK
  chmod +x "$hook"
}

# A runner is named as remote-sync names it; the login it syncs with is
# the one to run the job as (wx64-debian has no ssh alias, and its user
# is root, not ours).
ssh_to() {
  local f="$HOME/.cache/remote-sync/devices/$1" user addr
  if [[ -r $f ]] && read -r user addr <"$f" && [[ -n $addr ]]; then echo "$user@$addr"; else echo "$1"; fi
}

# The login shell leads the job's process group; its pid stays written
# down only while the job runs, so stopping it never reaches a group
# that has since been reused.
run_job() {
  local host=$1 job=$2 env=$3 cmd=$4
  ssh "$(ssh_to "$host")" "echo \$\$ > $PIDF; cd ~/work/$NAME && $env && export MARSPOT_GIT_SHA=$GIT_SHA && rustc -V && \
    $cmd bin/_bounded.sh $TIMEOUT bin/ci-remote.sh --job $job; rc=\$?; rm -f $PIDF; exit \$rc" </dev/null
}

stop_job() {
  ssh -o ConnectTimeout=5 "$(ssh_to "$1")" "
    if [ -f $PIDF ]; then kill -TERM -- -\$(cat $PIDF) 2>/dev/null; rm -f $PIDF; fi" \
    </dev/null >/dev/null 2>&1 || true
}

mac="" linux=""
interrupted() {
  echo "==> interrupted; stopping the jobs on $MAC and $LINUX"
  [[ -n $mac ]] && { stop_job "$MAC"; kill "$mac" 2>/dev/null; }
  [[ -n $linux ]] && { stop_job "$LINUX"; kill "$linux" 2>/dev/null; }
  exit 130
}
trap interrupted INT TERM

cd "$ROOT"
install_hook

# One run at a time from this machine.  Every checkout syncs into the
# same remote tree and builds in the same target dir: a second run that
# started while the first was testing replaced the files under it, and
# its build put a session binary of another build where the first run's
# tests look for theirs (eight self_execv failures, twice).
# one run per remote copy: two copies do not share a build tree
LOCK_LOCAL="/tmp/marspot-ci-remote.$NAME.lock.d"
said=0
until mkdir "$LOCK_LOCAL" 2>/dev/null; do
  if ! kill -0 "$(cat "$LOCK_LOCAL/pid" 2>/dev/null)" 2>/dev/null; then
    # a run that just made the directory has not written its pid yet
    sleep 2
    kill -0 "$(cat "$LOCK_LOCAL/pid" 2>/dev/null)" 2>/dev/null || rm -rf "$LOCK_LOCAL"
    continue
  fi
  (( said )) || echo "==> waiting for another ci-remote run (pid $(cat "$LOCK_LOCAL/pid"))"
  said=1
  sleep 5
done
echo "$$" > "$LOCK_LOCAL/pid"
trap 'rm -rf "$LOCK_LOCAL"' EXIT
clean=1
[[ -z "$(git status --porcelain)" ]] || clean=0
tree="$(git rev-parse 'HEAD^{tree}')"
# the copies have no .git: the binaries built there name this commit
GIT_SHA="$("$ROOT/bin/_git-sha.sh")"

remote_sync "$MAC" --name "$NAME" >/dev/null
remote_sync "$LINUX" --name "$NAME" >/dev/null
# a checkout that moved during the syncs left copies of neither tree:
# the build says so and no pass is recorded for $tree
GIT_SHA="$("$ROOT/bin/_git-sha.sh" "$GIT_SHA")"
moved=0
if (( clean )) && [[ "$GIT_SHA" == *-dirty ]]; then moved=1; clean=0; fi

echo "==> macOS job on $MAC, Linux job on $LINUX"
run_job "$MAC" mac 'export PATH=$HOME/.cargo/bin:/usr/local/bin:$PATH' \
  "/usr/local/bin/bench-lock heavy --max-wait $MAX_WAIT $(lock_until "$TIMEOUT" ci "$NAME") $(lock_key ci remote-mac)" > "$LOGS/mac.log" 2>&1 &
mac=$!
run_job "$LINUX" linux 'source ~/.cargo/env && export PATH=$HOME/.bun/bin:$PATH' \
  "/usr/local/bin/bench-lock heavy --max-wait $MAX_WAIT $(lock_until "$TIMEOUT" ci "$NAME") $(lock_key ci remote-linux) nice -n 19" > "$LOGS/linux.log" 2>&1 &
linux=$!

rc=0
wait $mac || { rc=1; echo "==> macOS job FAILED:"; tail -40 "$LOGS/mac.log"; }
wait $linux || { rc=1; echo "==> Linux job FAILED:"; tail -40 "$LOGS/linux.log"; }
mac="" linux=""
echo "    logs: $LOGS"
(( rc == 0 )) || exit 1

if (( clean )); then
  mkdir -p "$GIT_COMMON/ci-pass"
  touch "$GIT_COMMON/ci-pass/$tree"
  echo "==> passed; tree $tree may be pushed"
elif (( moved )); then
  echo "==> passed, but the checkout moved during the sync: nothing recorded"
else
  echo "==> passed, but the working tree has uncommitted changes: nothing recorded"
fi
