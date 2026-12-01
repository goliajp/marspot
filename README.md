# Marspot

A macOS terminal written in Rust, for people who keep a lot of sessions
open and run coding agents in most of them.

Metal for drawing, AppKit through Rust bindings, one process per pane.
No Swift, no Xcode project — `cargo build` produces the whole thing.

> **Status: 0.6, pre-1.0.** Signed and notarised builds are on the
> [releases page](https://github.com/goliajp/marspot/releases/latest);
> an installed copy checks there and updates itself in place, and the
> panes keep running through the update. Expect missing terminal
> features (see [Known gaps](#known-gaps)).

## Why another terminal

Two things it is built around, both measurable:

**It stays cheap when you keep 20 panes open.** Each pane is its own
process that owns its PTY; the window process draws, and nothing
animates when nothing changes. Idle panes cost close to nothing, and a
pane that crashes does not take the window with it.

**It treats a coding agent as a first-class program, not as text.**
Marspot knows which agent is running in which pane, what it is doing
right now, and what it costs — and it can act on that: switch an
account that has run out of quota and pick the conversation back up,
hand a session from one agent to another, park a pane that has been
idle and bring it back on a keystroke.

## Requirements

macOS 15.0 or newer, Apple silicon. Intel Macs are not supported and
are not planned: the renderer targets Metal on Apple silicon and the
performance numbers below are what the design is for.

## Where it keeps things

Everything is under `~/Library/Application Support/marspot`:

| | |
|---|---|
| `sessions/<id>/` | one directory per pane: its scrollback, its byte log |
| `binaries/` | the version running now, and the one staged next |
| `settings.toml` | your settings, read live — edit it and the next sweep uses it |
| `usage/<agent>-usage.json` | how much of each agent account is used, for other programs too — format in [docs/usage-feed.md](docs/usage-feed.md) |

An older version kept this under `~/Library/Caches/marspot`, and a
symlink is left there so anything that still computes the old path
finds the new one. An empty `logs/` may be left from that era too — the
log has not been written there since.

The log is where macOS keeps logs: `~/Library/Logs/Marspot/marspot.log`,
holding what every layer wrote, rotated and bounded.

The app itself is wherever you put it — `/Applications` when it came
from the disk image, `~/.local/Marspot.app` when it was installed from
a source checkout.

A source install may also leave one LaunchAgent,
`com.marspot.land-bundle`. It is armed only when an update has been
staged and the running app is holding the old binary open; it waits
for the app to quit, swaps the bundle, and reopens. Nothing is installed to keep the app running or to start it at
login.

## Uninstalling

```sh
launchctl bootout "gui/$(id -u)/com.marspot.land-bundle" 2>/dev/null
rm -f  ~/Library/LaunchAgents/com.marspot.land-bundle.plist
rm -rf ~/.local/Marspot.app
rm -rf ~/Library/Application\ Support/marspot ~/Library/Caches/marspot
rm -rf ~/Library/Logs/Marspot
```

That is all of it: no receipt in the package database, nothing in
`/usr/local`, and no line added to your shell's rc files. Panes are
child processes of the app and go when it does.

## Building

```sh
cargo build --release
```

Three of the binaries that come out are the terminal: `marspot-shell`
owns the window and supervises, `marspot-core` draws, and one
`marspot-session` runs per pane and owns that pane's pty — a pane that
crashes takes nothing else with it. `marspot-peer` carries messages
between the agent sessions running in panes. `marspot` opens no window:
it holds the headless benchmarks (`marspot --bench <mode>:<arg>`).

## Performance

Measured on a Mac mini at load 1.4 to 2.5 (M-series, macOS 27.2.1),
marspot and Ghostty on 2026-11-25, iTerm2 and Terminal on 2026-11-22,
every terminal driven through its own GUI, four rounds each; the
first round is a warm-up and each number is the median of the other
three. Throughput of `cat`-ing a prepared byte stream, MB/s, higher is
better:

| stream | marspot | Ghostty 1.4.0 | iTerm2 3.7.9 | Terminal 2.15 |
|---|---:|---:|---:|---:|
| ASCII | **302.5** | 283.4 | 81.8 | 38.5 |
| mixed | **269.4** | 246.2 | 21.6 | 37.3 |
| CJK | **291.1** | 262.0 | 9.5 | 36.0 |
| emoji | **297.0** | 275.7 | 0.4 | 39.7 |

Read that table with its limits in mind, which are real:

- It measures how fast a terminal reads and parses a PTY, nothing else.
  It says nothing about frame rate or input latency. A terminal that
  coalesces frames does less drawing work here, and that is a
  legitimate design choice rather than cheating.
- One machine; marspot and Ghostty in one run. Between rounds neither
  moved by more than about 5 %, and on every stream marspot's slowest
  round was faster than Ghostty's fastest. marspot and Ghostty ran in
  windows of the same 99 by 35 cells; iTerm2 and Terminal opened at
  their own default sizes.

The harness is in `bench/` and `bin/bench.sh`. A benchmark you cannot
re-run is a marketing claim, so the intent is that you re-run it.

## Keys

Everything not listed goes to the program in the pane, unchanged.

| | |
|---|---|
| `⌘,` | Settings… |
| `⌘H` | Hide Marspot |
| `⌥⌘H` | Hide Others |
| `⌘Q` | Quit Marspot |
| `⌘N` | New Window |
| `⌘T` | New Pane |
| `⌘W, Esc` | Close Panel |
| `⌘C` | Copy |
| `⌘V` | Paste |
| `⌘F` | Find |
| `⌘↑` | Jump to Previous Command |
| `⌘↓` | Jump to Next Command |
| `⌘B` | Show or Hide Sidebar |
| `⇧⌘L` | Layout |
| `⇧⌘P` | Process Monitor |
| `⇧⌘C` | Agent Accounts |
| `⇧⌘H` | Helpers |
| `⌃⌘F` | Enter or Exit Full Screen |
| `⌘M` | Minimize |
| `⌘[` | Previous Pane |
| `⌘]` | Next Pane |
| `⌘1 – ⌘9` | Pane 1 – 9 |
| `⌘/` | Keyboard Shortcuts |

The same commands are in the menu bar, and ⌘/ lists them in the app. Closing a pane ends its session, so no key does it. Esc pressed three times in five seconds ends a stuck agent session.

## Known gaps

Honest list, because you will hit these in the first hour:

- OSC 8 links in history kept on disk survive scrolling back and a
  restart. Links still on screen are lost when the session is
  updated or restored from a snapshot, and so are links in history
  kept in memory. A change of window width turns the links already
  in history into plain text; links on screen keep working.
- OSC 8 links open only `http`, `https`, `file` and `mailto` targets.
  A link to anything else is shown as plain text, on purpose: the
  target comes from whatever program writes to the pty, and opening
  it hands it to whichever app claims the scheme.
- No OSC 7 (working directory; the pane's directory is read from its
  process instead). OSC 52 puts text on the clipboard; reading it
  back is refused on purpose, because answering hands any program
  that can write to the pty whatever you last copied.
- There is no terminfo entry of its own. `TERM` is set to
  `xterm-256color`, and every standard capability of that entry is
  tested against marspot (the extended ones, such as the cursor
  shape or the modified-key strings, are not), with these
  exceptions: Backspace sends DEL (0x7f) rather than the entry's ^H,
  as every macOS terminal does; no key sends the
  keypad's Begin (`kb2`), since a Mac keypad has no NumLock; the
  keypad's Enter sends Return, not `ESC O M`, because zsh binds
  nothing to that at the prompt; and the printer sequences are
  ignored, since there is no printer, so what a program prints stays
  on screen. Blinking text (SGR 5) is drawn steady.
- The settings panel offers the theme (dark, light, high contrast),
  the language, the terminal font and its size, and a handful of
  behaviours. Key bindings are not configurable yet — the keys listed
  above are the keys.

## Licence

Dual licensed under [Apache 2.0](LICENSE-APACHE) and
[MIT](LICENSE-MIT), at your option.
