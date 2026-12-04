#!/usr/bin/env bash
# bin/test.sh — run the workspace test suite (all targets) via cargo-nextest.
#
# Why nextest over `cargo test`: per-test process isolation surfaces
# panics with their owning test name, parallel scheduling cuts wall
# clock noticeably at ~140 tests, and the failure output is one line
# per failure instead of a wall of output to grep through.
#
# Passes through any extra args:
#   bin/test.sh parser::
#   bin/test.sh --failure-output immediate

set -euo pipefail

# The suite here is the authoritative one, so it runs the tests that
# need a real pty and process tree.  CI skips those and says so.
export MARSPOT_PTY_INTEGRATION=1
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
# --workspace so the marspot-term crate's tests (the terminal engine —
# parser/grid/terminal/scrollback/… extracted for target #4) run too,
# not just the GUI crate's handful of lib tests.
#
# `--all-targets` (instead of `--lib`) includes integration tests —
# in particular `crates/marspot-term/tests/it/scrollback_display.rs`, the
# user-perspective gate that catches scrollback display bugs (blank
# pushes leaking into scrollback, torn-write history loss, scroll
# cap mismatches, resize content corruption) BEFORE they ship.
#
# Running the suite INSIDE a marspot terminal inherits the pane's
# MARSPOT_SESSION_ID (L3 exports it to its shell).  With it set,
# every `Terminal::new` in the tests opens the REAL state dir's
# sessions/<id>/scrollback.bin and overwrites the pane's on-disk
# history (bit us 2026-07-03: session 347's scrollback truncated to
# test residue).  Unset it before any test process spawns.
unset MARSPOT_SESSION_ID
# 2026-08-10:同一类事故的另一半。`unset MARSPOT_SESSION_ID` 只挡住了
# 测试**写**真实 scrollback;测试**读**真实状态一样有害 —— settings 落地
# 之后,一条断言默认回收阈值的测试在作者从面板里把回收关掉那天开始失败,
# 而且只在他的机器上失败。测试报告的是它所在机器的状态,不是代码的状态。
# 整个测试进程树钉在沙箱状态目录上;需要真实目录的测试自己覆盖。
#
# A new directory per run, removed when it ends: the fixed
# /tmp/marspot-test-state was shared by consecutive runs and by
# worktrees, so one run's leftovers were the next one's input.  A
# directory the caller passes in is used as given and left alone.
#
# Processes the run leaves behind (a session process a killed test never
# stopped, a daemon in a session of its own) are ended first, by the
# run's mark in their environment (bin/_test-run-reap.sh).
# shellcheck source=bin/_test-run-reap.sh
source "$ROOT/bin/_test-run-reap.sh"
if [[ -z ${MARSPOT_STATE_DIR:-} ]]; then
  MARSPOT_STATE_DIR="$(mktemp -d /tmp/marspot-test-state.XXXXXX)"
  test_run_mark "$MARSPOT_STATE_DIR"
else
  test_run_mark ""
fi
export MARSPOT_STATE_DIR
# the shared accounts directory (leases, usage readings) is the run's
# own, so no test ever touches the real one
export MARSPOT_ACCOUNTS_DIR="${MARSPOT_ACCOUNTS_DIR:-$MARSPOT_STATE_DIR/accounts}"
# 2026-07-28 事故:nextest 默认并发 = 核数(此机 14),811 个测试里
# 一批要各自初始化 Metal / CoreText 的重进程(每个 ~130MB)齐发,
# 32 个测试二进制两分钟内并发拉起,16 个同时抢一把内核 rwlock 写锁,
# tccd 跟着卡进不可中断等待,WindowServer 主线程同步等 tccd 40 秒 →
# 被 watchdogd 击杀,整机强制重启。上限压到 6(可用 MARSPOT_TEST_JOBS
# 覆盖);测试墙钟略增,换的是"跑测试不会把宿主机跑死"。
# --all-features so optional code still gets tested.  `--snapshot` and
# its PNG writer live behind the `snapshot` feature to keep them out of
# the shipped binary (2026-08-11); off by default they also vanished
# from the suite, and a tool whose checksums nobody checks is a tool
# that writes files no viewer opens.  Shipping lean and testing full
# are not in conflict.
# Tests that spawn a real L3 exec `target/<profile>/marspot-session`,
# which is a plain binary and not a test target.  `nextest
# --all-targets` builds each bin's *test harness*; it does not relink
# the bin itself, so that file can be hours stale while the suite
# reports green — the test then drives yesterday's session process.
# Cost the first time this was noticed (2026-09-01): a wire change
# visible in L3's own log, invisible to the assertion watching for it.
cargo build --bin marspot-session
# The install-layers tests read the shell, now in a package of its own,
# whose binary the root package's tests are not given by cargo.
cargo build --bin marspot-shell
# Same for the peerbus inbox tests, which start a real relay.
cargo build -p marspot-peer --bin marspot-peer --bin marspot-mail
# The embed tests drive the example host as a separate process.
cargo build -p marspot-embed --example embed_host
# The pixel snapshots compare against a committed baseline only under
# `check`.  Without it they render, assert nothing, and report green —
# which is how a layout change could have moved every row in the dev
# panel with the whole suite passing.  A machine with no GPU skips the
# render itself; that is the test's own business, not this flag's.
export MARSPOT_FONT_SNAPSHOT="${MARSPOT_FONT_SNAPSHOT:-check}"
# Loading a system symbol registers the process with LaunchServices, and
# a test that renders the chrome outside the lib's own unit tests (a
# core binary's tests, a core a test starts) would draw them live: one
# app registration on the runner per such process.  The masks AppKit
# drew, recorded (bin/appkit-fixtures.sh checks them against it).
export MARSPOT_TEST_ICON_MASKS="$ROOT/tests/fixtures/appkit/icon-masks.bin"
cargo nextest run --workspace --all-targets --all-features \
  --test-threads "${MARSPOT_TEST_JOBS:-6}" "$@" || exit $?

# nextest does not run doctests, so for as long as this script was the
# gate, a doc comment that rustdoc tries to compile could not fail
# anything.  Found 2026-10-01 via `bin/soak.sh`: two `///` blocks
# indented four spaces -- which is how rustdoc is told "this is Rust" --
# held a blend equation, and `final.rgb = …` is not Rust.  Cheap to run:
# this tree has a handful of doctests and they are all `ignore`.
#
# Filtered args are nextest expressions this does not understand, so a
# filtered run skips the doctests rather than failing on the flag.
# Flags alone (`--no-fail-fast`) are not a filter.
filtered=0
for a in "$@"; do [[ $a == --* ]] || filtered=1; done
if (( ! filtered )); then
  cargo test --doc --workspace --quiet || exit $?
fi
