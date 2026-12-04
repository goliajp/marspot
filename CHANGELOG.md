# Changelog

Notable changes for people using Marspot.

Per-layer version numbers live in `version-vector.toml`.

## 0.25.0

- After Marspot updates itself, the version label in the toolbar shows
  the change from the old version to the new one for a few seconds, so
  you can see that the update arrived.
- The accounts panel scrolls when it holds more accounts than fit, by
  three rows per notch of a mouse wheel, and its usage chart has a row
  for every account, including Codex accounts and account numbers of
  two digits.
- A new account is taken up while Marspot runs: once you log in to a new
  numbered profile, Marspot plans with it, offers it in the menus and
  can start helpers on it, without a restart. An account nobody is
  logged in to is offered in no menu and chosen for no helper, and a
  helper asked for on such an account names the command that logs it
  in. A login replaced by another one keeps nothing of the old one's
  usage, and one login reachable under two numbers counts as one
  account.
- A running helper can be given more time: `marspot-peer helper extend
  NAME --minutes N`, or `HelperExtend` from an agent. Of Marspot's panes,
  only the one that started it can extend it (a command run outside
  Marspot's panes is not checked), and the total stays within six hours. A helper is reminded once, shortly
  before its time ends, to write down where it stands. `--resume` takes
  the helper's name or its conversation id; with several helpers in one
  directory, a bare `--resume` lists them instead of guessing. These
  need the `marspot-peer` of this release: install its disk image once
  (an update from within Marspot does not replace `marspot-peer`).
- One failed usage reading no longer counts an account as logged out, so
  its panes are not moved away because of it.
- A message sent to a Codex pane while Marspot was updating itself could
  be accepted and then never arrive. It is now handed over again after
  the update, and only if the pane had not already taken it up. A
  message that still cannot be delivered is reported as failed to the
  pane that sent it and, with the `marspot-peer` of this release, also
  to the pane it was for.

## 0.24.0

- You can read your Mac's panes and agent conversations from a browser.
  Switch remote access on in the settings file (`remote_enabled = true`,
  `remote_relay = "<relay host:port>"`), make a pairing string with
  `marspot-remote pair` (its options are in `apps/web/README.md`), and
  open the web client (`apps/web`) with it. The program is in
  `Marspot.app/Contents/MacOS`, and after an update from within Marspot
  in `~/Library/Caches/marspot/binaries/current`. The page reaches your
  Mac through a relay (`marspot-relay`) that passes only sealed
  messages; everything between the browser and your Mac is end-to-end
  encrypted, and this version is read-only. Your Mac connects to the
  relay over TLS. A device that lost its record pairs again with a new
  string, and a refused pairing says why: the string expired, was used
  or was replaced, or your Mac knows the browser under another key. With
  remote access off nothing runs and nothing listens.
- A window you close while Marspot runs stays closed. Before, a closed
  window that still had running panes came back the next time Marspot
  started.
- After the machine restarts, Marspot no longer goes back to an older
  version. The copy of Marspot it starts from after a restart could be
  an old one, which then installed the last published release over the
  newer build you had. Marspot now refuses to apply an update older than
  the build it runs, and every install refreshes that copy.
- A helper asked for on a named model starts whenever some account still
  has that model left, even when every such account is past the default
  stop line or the room kept for its panes; `marspot-peer helper start`
  and `marspot-peer run` then say that the helper went past the default
  stop and how much is left there (they say so only with the
  `marspot-peer` of this release, see the last entry). A refusal names
  the limit behind each account: quota used up, a login needed, refused
  by the service, your own stop, or no fresh reading.
- Claude accounts with a five-hour limit are planned with it. A pane
  refused only on its five-hour window may wait for the window to renew
  when that is soon and its account has its week left; otherwise, and
  always for a helper, Marspot moves it to an account with room. An
  account's five-hour refusal ends when its window renews, not five
  hours after the refusal.
- Marspot recognises the login screens of Claude Code, Codex, Gemini and
  Kimi as the CLIs really draw them, so a pane in the middle of a login
  is not moved, and a login that ends without success, or that wrote its
  credentials, is noticed at once.
- `marspot-peer pane open` answers within five seconds even when the app
  is too busy to publish a fresh view.
- Marspot keeps each message that one agent's pane sends to another
  until it was read there. If the agent it was handed to restarts before
  reading it, the next one in that pane gets it; if it cannot be
  delivered, the sender is told why. An agent that ends its turn without
  answering a question has the text of that turn sent back to the pane
  that asked.
- A message for an idle Kimi that arrives just after it took the one
  before wakes it too. It could wait until you sent the next prompt.
- An update from within Marspot does not replace `marspot-peer`, the
  program behind the agents' hooks and the `marspot-peer` command. With
  the one from an earlier release messages are handed over as before:
  Marspot does not learn whether a Claude Code, Gemini or Kimi agent
  read one, so it does not hand it to the next agent after a restart,
  and the text its turn ends with is not sent back. Also missing then:
  what became of a message, told after `SendMessage`; the answers still
  owed, in `ListAgents`; and `helper start` and `run` saying that a
  helper went past the default stop. To get all of this on your Mac,
  install the disk image of this release once.

## 0.23.0

- An agent you start yourself in a pane, for example to log in to an
  account, is no longer moved to another account by Marspot, as with an
  account you pick yourself. Marspot could move such a pane within a
  minute, while you were still logging in.
- When a Codex pane answers a question another pane asked, the answer
  now reaches the pane that asked even if the agent there restarted in
  the meantime, and the Codex pane shows a line saying where the answer
  went or that it could not be delivered. Codex is asked to reply to
  the asking pane by its name; Marspot sends the answer itself only
  when the agent did not. Before, an answer to an agent that had
  restarted was lost while the log said it was delivered.
- A Claude pane you put on an account or a model yourself, with its
  badge, the badge menu or `/model`, now stays there. Marspot moved such
  a pane away again within a minute when the pane had been refused
  Fable earlier that day, even after you switched it to another model,
  or when the usage readings showed the account's Fable used up. Now
  only a refusal of the model the pane runs, arriving after your
  choice, or the account's week renewing, lets Marspot move it again; a
  move Marspot had already announced for the pane is called off.
- Each account's login now shows when it needs you. The account's
  badge and its card in the accounts panel turn yellow when the login
  ends within three days and red within a day or once it has ended, and
  Marspot tells you once at each step. Claude and Kimi logins show the
  date they end; Codex and Gemini, which do not say, turn yellow or red
  when the CLI has not renewed its login for a long time or was refused.
  A card whose quota is used up keeps showing that first.
- The usage files Marspot writes for other programs to read
  (`docs/usage-feed.md`) carry each account's login dates. No token is
  ever written.
- `marspot-peer run` no longer refuses a second run on an account right
  after a first one finished. A finished run held its account's room
  for up to a quarter of an hour.
- Programs that embed Marspot's library pick Claude accounts under the
  same rules as the app and share the app's record of who uses which
  account, so the two never put more sessions on an account than its
  quota allows; when the app is not running, the library reads usage
  itself.
- A pane started at the same moment as another no longer misses the
  key Marspot uses to confirm what the pane submitted.

- Usage readings come only from Marspot's own collector. It collects
  every account's usage itself all the time and never reads a usage
  file another program keeps, even a fresh one. Stored resets that
  Marspot did not read itself, which includes every Claude account's,
  are no longer shown or used.

- Marspot now works out whether a resting Claude pane that runs Fable
  should move off an account whose Fable limit would run out before it
  renews, to an account where Fable lasts longer, and whether a pane
  that does not run Fable should move to free Fable quota another pane
  needs. By default it only writes each move worth making to its log
  and makes none. With `sched.value_moves = live` in the settings file
  (and `claudecode.rebalance` live) it makes them: the pane is told a
  minute before it moves, one pane moves at a time, a pane that is
  working or that changed account within the last day is not moved,
  and these moves count toward the day's limit on moves.
  `sched.value_moves = off` stops the log lines of moves too.
- Marspot no longer moves a resting Claude pane back to the account it
  left within the last day.

## 0.22.2

- The limit on how many times a day Marspot moves your Claude panes
  between accounts now counts every move it chooses to make: moves to
  save quota that would lapse, moves off an account that is running
  short, a helper's move and a planned switch. Before, only the first
  kind counted, so a day could hold more moves than the limit says.
  When one move of the day is left and several are due at once, for
  example a planned switch and a move to save quota, Marspot now makes
  one of them and the others wait for the next day; before, it could
  make two. A move Marspot is forced to make, off an account that has
  run out or that refused the pane, does not count, so a morning of such
  moves no longer stops Marspot from using an account's quota before it
  renews. A move you make yourself with the badge does not count
  either, nor does a move Marspot holds back, for example while you are
  working in that pane.
- Marspot counts all of a Claude pane's usage again while the pane waits
  for its background agents. A session that wrote nothing for a while
  could drop out of the files Marspot read, and the usage its agents
  added meanwhile, about two percent, went uncounted, so accounts were
  a little fuller than Marspot believed. Usage read just before a pane
  closes is also no longer lost.
- A helper started from a pane just after the pane's agent quit no
  longer takes that agent's permission. For a second or two after the
  agent exited, Marspot could still read it as the pane's agent, so a
  helper could start without asking even though the pane was back at
  its shell; it now asks.
- A Claude pane that its account refuses now moves to an account that
  still takes it straight away. A pane nobody was working in was kept
  off every account where someone was working, so when only such an
  account had room left, for example the only account with Fable left,
  the pane stayed on the refusing account and did nothing, for half an
  hour or more.
- After the machine restarts, every pane's shell starts again in the
  directory the pane was in. A pane could start at `/` or in an
  unrelated system folder, because Marspot read the directory of a
  process that had taken over the old shell's process number.
- After the machine restarts, or after Marspot updates itself, an agent
  in a pane draws to the pane's real size. A pane could keep the size
  Marspot first started it with, so the agent drew more rows than the
  pane shows and its bottom part was misplaced.
- Opening Marspot while it is restarting or updating itself, or right
  after quitting it, now brings up its window. A click on its icon in
  that moment could be lost, and Marspot then ran without a window until
  it was opened again.
- Marspot's record of what agents did through pane control (the
  pane.audit log) no longer loses its latest lines. On a busy machine a
  read of the log could miss them, and lines held for merging were lost
  when Marspot updated itself or quit.

## 0.22.1

- After Marspot updates itself with several windows open, every window
  shows its panes again. A key pressed into a pane that was still
  reconnecting could make Marspot's drawing process exit; it restarted,
  but windows that had not drawn yet stayed black until Marspot was quit
  and opened again. Such a key is now ignored, and a restarted drawing
  process is given every window.
- A helper never runs with more permission than the pane that started
  it, for Claude, Codex, Gemini and Kimi alike. Under a pane that runs
  without permission prompts a helper in mode auto does too; under any
  other pane it asks. A mode or extra flag given to a helper may lower
  its permission but never raise it above the parent pane's; a flag that
  would, or one Marspot does not know, is refused with its name. A Codex
  helper in a container follows the same rule. Replies from a helper
  that runs like its parent pane are no longer held for confirmation by
  Claude Code, and a stopped helper is reported as waiting for a
  permission answer only when its screen shows one.
- Kimi's `--auto` and `--yolo` were read the wrong way round: a Kimi
  session started with `--auto` (never asks) is now treated as running
  without prompts, and one started with `--yolo` (still asks before a
  risky command) as prompting.
- Badges, the sidebar, helper panel titles and the helper strip name a
  model by one short label, such as opus5.5, fable5.2, gpt5.5c or
  gem2.5fl, without release-stage words or build numbers; Gemini's Auto
  shows the model it routed to.
- Moving the pointer outside a window no longer writes a log line for
  every move.

## 0.22.0

- A helper started on a named model goes to an account that still has
  that model left, after what the account's own panes will use; a
  session on Opus can hand Fable work to a helper this way. A named
  model is never swapped for another; a model filled in for you falls
  back to the usual choice when no account has it. A helper can be given
  a stop (`stop_at`), and by default stops before it eats into what the
  account's other panes need.
- `marspot-peer run --agent claude|codex --model M -- <command>` runs a
  non-interactive command on an account that has that model left, keeps
  one batch on one account, prints one line on stderr naming where it
  landed (`--quiet` turns it off), exits 75 with the reason when no
  account can take it, and otherwise passes the command's exit status
  through.
- A pane can be given a name of its own (`marspot-peer pane set PANE
  --name NAME`, or when opening it), which other sessions can address it
  by and which survives updates and restarts.
- A pane can be kept (`marspot-peer pane keep PANE`): Marspot opens it
  again in the same directory with the same agent when it is gone, asks
  once before you close it, and marks it in the sidebar when its agent
  is not running. Gemini and Kimi panes now get their last conversation
  back after a restart, as Claude and Codex panes do.
- When a helper is lost to a restart, or closed because its parent pane
  had no agent for ten minutes, the session that started it is told,
  with whatever result it had written.
- After Codex quits, or after a Codex account switch, what Codex printed
  on its way out and the next command's output start at the left edge
  again, also on a busy machine, where a program restoring settings it
  had saved earlier used to bring the stepped lines back.
- A Codex account switch or refresh first asks Codex to quit with its
  own keys and waits up to ten seconds before signalling it. It no
  longer types those keys when Codex is not reading them raw or is in
  the middle of a turn; it signals Codex directly instead.
- Codex panes can be moved between accounts automatically; for now this
  only records what it would do (`codex.allocation = dryrun`).
- The account planner no longer sends a pane a switch notice for a move
  it then postpones.

## 0.21.0

- A planned account switch is now a timed restart: the session gets a
  note in its inbox, and a minute later the pane switches, resuming the
  same conversation on the new account with what you had typed kept.
  It no longer waits for the session to fall quiet. If you are typing in
  that pane, the switch waits until a few seconds after your last key,
  at most a minute more. The same holds for a pane moved because its
  account refused it, and for a Codex pane moved off paid credits.
- The account planner climbs towards switching panes by itself on
  evidence that comes up whether or not accounts are short, and steps
  back on its own if a switch goes wrong.
- A pane's title count (+N), the rows under the pane, the sidebar tree
  and the helper panel now always agree: a pane made another's child
  through "Belongs to…" shows its row under the parent wherever it is
  displayed, and a count cut at 24 reads "24+". A row you clear stays
  cleared after a restart or an update.
- Claude panes whose only background process is Marspot's own helper
  service are no longer treated as busy.
- Gemini keeps installing and updating when the newest release ships no
  build for this Mac, from the newest release that has one, and never
  goes back to an older version.
- A switched pane whose program redraws a status line every second is
  recognised as ready within about a second and a half.
- The planner now models Claude's Fable allowance as half of the weekly
  allowance, with Fable use counting toward both, as Claude does.

## 0.20.0

- The sidebar lists each pane's children under it, with a short code
  before every name. A row's menu can make a pane the child of another
  or a top-level pane again, and closing a pane that has children asks
  first. Panes nest two levels at most.
- "Replace with…", in a pane's right-click menu or its sidebar row's
  menu, puts a hidden pane, or a new shell, into the slot of the pane
  in use, and swaps the two.
- A pane counts as shown only when its window really draws it: a pane
  past a full grid is listed as hidden, and choosing it brings it into
  view next to the current pane.
- A pane in a minimized window has a hollow dot until the window comes
  back. View › Helpers (⇧⌘H) opens the helper panel at any time.
- After a restart, Claude Code and Codex panes that were idle are
  resumed on the account and model they were using, without anyone
  typing.
- A Codex pane is no longer handed into a new conversation when you
  switch its account and Marspot does not know its conversation: the
  switch is refused with a note on the badge. Codex panes started
  without the conversation on their command line are recognised again.
- When a Codex account has used up its weekly allowance, its panes move
  to another Codex account that still has allowance, at the next moment
  nothing is running in them, instead of spending paid credits. The
  setting sits in the settings panel's new Codex group; its other two
  choices do not move panes yet.
- The settings panel's switching row (steady, balanced, full use) now
  drives the account planner, which takes over account choices step by
  step after its checks pass, and steps back on its own if a switch
  goes wrong.
- Input sent by another agent wakes a pane whose agent was asleep.
- Unix socket paths longer than 104 bytes work.

## 0.19.0

- The settings panel chooses the terminal font family and size. The
  change reaches every open window at once, without a restart. Only
  monospaced faces already installed on the Mac are offered.
- Cmd-Up and Cmd-Down jump to the previous and next command prompt in
  a pane's history, for shells that mark their prompts (OSC 133). The
  prompt you land on is highlighted for a moment.
- Scrolling back through a pane while its program keeps printing no
  longer makes the view jump on the next scroll step.
- Before Marspot installs an agent CLI (Claude Code, Codex, Gemini or
  Kimi) for the first time, it asks above the focused pane; answer with
  Ctrl-Option-Y or Ctrl-Option-N. The settings panel keeps each answer,
  and a no also stops Marspot's own updates of that CLI (Claude Code
  and Kimi still update themselves).
- Marspot no longer changes the default model of every Claude Code
  account. Each Claude Code session it starts or restarts is given its
  model explicitly, `/model` typed into a Claude Code prompt is sent
  only after you confirm it with y, and a program cannot send `/model`
  into a Claude Code prompt.
- The accounts panel lists the usage resets Marspot can read (Codex
  reset credits today), and a reset is claimed from there with two
  presses.
- Usage readings, account balancing and account switches rely only on
  what Marspot collects itself; no outside service is needed.
- A pane can open in a window of its own (`marspot-peer pane open
  --new-window`, or `new_window` in the PaneOpen tool).
- `marspot-peer send --from NAME` lets a program outside any agent
  session message a pane, which sees it as from `external:NAME`.
- Quitting Marspot and opening it again right away no longer leaves a
  stray icon in the Dock.
- The +N in a pane's title and the helper rows under it count the same
  panes, and with the helper rows turned off the +N updates as soon as
  a pane's helpers change, even while the pane is idle.
- A working agent's badge ends with a static mark instead of a spinner
  that stopped moving.
- Output that arrives in small pieces while the Mac is busy costs less
  to draw.

## 0.18.0

- The helper rows under a Claude Code pane take only the rows they
  draw: under Claude's own subagent list they sit right below it with
  no empty rows. Each row names the agent and the model it runs on,
  shows the short title the caller gave the helper (HelperStart and
  `marspot-peer helper start` take `title`), and says `idle` when a
  helper has finished its turn and can be talked to again.
- An agent session can end processes of its own pane that it no longer
  needs, by pid and start time, with the `ProcStop` tool or
  `marspot-peer procs stop`; another pane's processes are refused and
  every stop is written to the control audit log.
- Quitting from the Dock right after an update or a reopen is no
  longer refused.
- The process panel shows real CPU percentages on Apple silicon (they
  read about 1/42 of the real value before).

## 0.17.0

- Claude Code sessions Marspot starts itself (account switches,
  helpers, handoffs) use Marspot's pane and helper tools without
  asking for permission each time. Your own Claude Code settings are
  not changed.
- With `madcawl-mcp` and `madcawl-shell` installed in `~/.local/bin`,
  every agent Marspot configures gets the madcawl page tools, and
  Marspot starts the page host on the first call and lets it go after
  five idle minutes.

## 0.16.0

- When the account a Claude Code pane runs on will not last
  two more hours at its current pace, its idle panes move to another
  account before they are refused; the slowest pane stays to use up
  what is left.
- Claude Code panes refused on their account, and clicks on the
  account badge, now choose the next account by how long each account
  can carry the pane and when it renews, keeping Fable for the panes
  that need it. Moving resting panes ahead of time to balance the
  accounts runs as a rehearsal for now: it is written to the log and
  nothing is moved (`claudecode.rebalance = dryrun`, the default; an
  older `on` reads as `dryrun`).
- New helpers spread over the accounts that have room, instead of all
  going to the one with the most left; a helper is not turned away
  when the accounts are short.
- Switching a Codex pane's account from its badge waits until the
  session may move and resumes the same conversation; while a turn is
  running it says why it does not switch.
- Codex panes are told ahead of time when their account is about to
  run out, and refusals are recorded; Codex panes are not moved
  automatically yet.
- Each Codex account's conversation write locks are shared, so one
  conversation cannot be written from two accounts at once; the
  change is made only while that account's Codex is not running.

## 0.15.0

- How many helpers can run at once now follows the machine's memory:
  as many idle helpers as fit in a quarter of it, from 4 on an 8 GB
  Mac to 24 on 48 GB or more (`control_shadows_total` in the settings
  still overrides it).
- The helper panel says on a helper's row when moving it to a window
  failed, and a helper moved to a window gets back the title its
  agent's plugin gave it.
- A helper working for a plain shell shows as stopped once it stops,
  instead of running until an agent starts in that pane.
- Codex helpers notify once per approval prompt even when the
  conversation above the prompt changes.
- The list of helpers under a Claude Code pane keeps its right edge
  when a task's own words look like a time or a status, and in narrow
  panes.
- Waiting for text in a pane is not fooled by long terminal-graphics
  or clipboard sequences, nor by sequences the terminal ignores.
- Closing panes no longer stalls the window while a session process
  takes its time to exit.

## 0.14.0

- The list of helpers under their pane is on by default. In a Claude
  Code pane it continues Claude's own list of agents, row for row in
  the same columns, glyphs and colours; it stays aligned when one of
  Claude's rows shows no time or tokens. Turn it off in Settings.
- Viewing a helper in a window with a single pane now says in the
  window's header which helper is shown and how to leave.
- Codex helpers can run in a container: they get only an access token,
  from an account whose token outlives the helper's time budget, and are
  started again with a renewed one when it is refused.
- Closing panes leaves no session process, no zombie process and no
  stray socket behind, and a closed pane does not come back as an empty
  session after the core restarts.
- Waiting for text in a pane no longer misses text printed just before a
  full-screen program starts, nor matches text drawn by one that has
  left.
- Helpers notify once per approval prompt across restarts, and follow
  the conversation their pane was handed to, not one after a `/clear`.

## 0.13.0

- A helper can be viewed in the pane it works for: the helper panel's
  View here, or `marspot-peer pane place <helper> peek`, shows the helper's
  live screen in its parent's place, at the same size, to type into and
  scroll; the parent's screen, scroll position and half-typed line come
  back unchanged. Another program cannot switch what is shown while you
  type there.
- An optional list of helpers under their pane (Settings, off for now):
  each helper's task, time and context size in the style of Claude
  Code's own list of agents, taken from the bottom rows of the pane. A
  click or the arrow keys from an empty input box view a helper, `x`
  stops it.
- `pane.run` in a pane that has just opened no longer answers with the
  shell's start-up status, and a command interrupted with Ctrl-C or
  ended by a syntax error is answered with its own status at once.
- An idle Codex that went back to an older conversation with /resume
  gets its inbox again after Marspot updates itself.

## 0.12.0

- A pane whose session has shadow panes shows how many after its title
  (`+2`), and the sidebar's bottom row counts them all. Either opens a
  panel with a row per shadow pane: its name, its task, how long it has
  run, and buttons to move it to a window or close it. Under each
  session are the buttons that close all of them, and that block or
  allow pane control from the session's directory. A pane's badge menu
  opens the panel too.
- A helper can run in a Linux container (`isolation: container`, or
  `marspot-peer helper start --container`), which needs Docker: it can write its working directory and nothing else of the
  Mac. Claude, Gemini and Kimi can be run so; Codex cannot yet. The
  image is built the first time. Claude gets only an access token, from
  an account whose token outlives the helper's time budget.
- Closing a pane no longer leaves its session's files behind now and
  then. The session's history is deleted only when the pane was closed
  in Marspot: a hangup from anything else saves the screen and keeps it.
  Closing a window while one of its panes starts keeps that pane, and
  closing a pane whose session is lost moves its history to the recycle
  directory for 14 days.
- A request to a pane right after it was opened is no longer refused as
  if the pane were an older build.
- Waiting for a text in a pane finds it when a clear, the text and the
  next prompt come at once, and is not misled by full-screen programs.
- Helper messages: an approval prompt is told once, also over an update
  of the app; a result written during an update is delivered; a session
  that moves to another agent keeps its helpers.
- Memory used while a pane printed a lot is given back when it is quiet
  in two cases where part of it stayed.

## 0.11.0

- A session can start helpers: other Claude, Codex, Gemini or Kimi
  sessions that work in the background on a task it hands them, under
  an account picked by the room left on it. The result comes back to
  the session that asked as a message; nobody has to open or watch
  anything. A helper ends with its time budget (30 minutes unless
  asked otherwise), when it is stopped, or with the pane that started
  it. The MCP tools are `HelperStart`, `Helpers` and `HelperStop`; on
  the command line it is `marspot-peer helper`. Helpers run without
  asking for each step; `helpers.mode` in the settings file changes
  that. Every start, stop and answered first-run screen is in the
  control audit log.
- A pane opened by an agent is answered with the name it is listed
  under, and a pane just opened or just closed is right in the next
  list.
- What an agent reads from a pane no longer contains the status line
  that running a command there types.
- A command sent to a pane right after another one waits until a slow
  prompt is drawn, in shells that mark where their prompt ends.
- Codex no longer asks before it runs one of Marspot's own MCP tools.
  Marspot sets `default_tools_approval_mode = "approve"` in the
  `marspot` MCP server entry it keeps in each Codex `config.toml`,
  which a Codex helper needs to answer the session that started it. A
  mode already set there is kept, for helpers too; set `"prompt"` to be
  asked. With `"approve"`, in every Codex session of the account,
  `PaneRun` and the other pane tools run without a Codex prompt and
  outside Codex's sandbox.
- A Codex, Gemini or Kimi session takes messages from its helper, and a
  helper from the session that started it, also when one of the two
  runs without permission prompts and the other does not.
- A message an agent sends in its first seconds waits, up to 20
  seconds, until Marspot knows which pane it runs in.

## 0.10.0

- Agents in Marspot panes can drive other panes. The `marspot-peer mcp`
  server gives Codex, Gemini and Kimi six tools: list panes, open a
  pane, type into one, run a shell command and get its exit status,
  read a pane's screen or wait for text, a prompt, quiet or the end of
  a command, and resize, move or close a pane. A new pane opens in the
  background by default, with no window, and ends with the pane that
  opened it. What a pane shows is handed back marked as screen text,
  not as instructions. A Claude that Marspot starts (after an account
  switch, a handoff or a reclaim) gets the same tools; any agent can
  use the `marspot-peer pane` command line, which a new
  `marspot-panes` skill describes to all four agents.
- A background pane opened in its parent's directory no longer changes
  the parent's name from `spg` to `spg#3381`; the background pane is
  always called by its full name.
- In a zsh pane, `exec bash` followed at once by a command sent from
  another pane no longer garbles that command in the macOS bash.

## 0.9.0

- A session told that its account is about to run out of quota keeps
  working. The notice says to carry on and expect to be moved to
  another account at any moment. Before, it asked the session to wrap
  up, and sessions stopped mid-task. After the move, by quota, by
  rebalancing or by hand, a session that had the notice is told to
  pick up where it left off, unless it was waiting for you.
- A Claude session whose request for the Fable model is refused, its
  own or a background agent's, is moved in the same scan to an account
  that still has Fable quota and told which request to send again. The
  pane is remembered as needing Fable for 12 hours, also across a
  restart, and is no longer moved away to leave Fable to other panes.
  When no account has Fable left it stays where it is.
- Text pasted into a program that asked for bracketed paste can no
  longer end the paste early. Paste markers inside the text are
  removed before it is wrapped, so the rest of the text reaches the
  program as pasted text, not as typed keys. Before, a pasted
  `ESC[201~` made everything after it run as if typed.

## 0.8.0

- Links a program marks with OSC 8 can be clicked. A marked link wins
  over one guessed from the text's shape. Only http, https, file and
  mailto targets open; a file link must point at this machine.
- A program ringing the bell (BEL) makes the system alert sound. A
  window sounds at most once every 250 ms, so a stream of bells does
  not turn into a stream of sounds. Before, BEL made no sound.
- A pane scrolled back into its history shows a scroll bar on its
  right edge. Drag it, or click beside it, to move through the
  history. It is not drawn while the pane shows the latest output.

## 0.7.0

- The settings panel is 480 points wide and the keyboard shortcuts
  panel 720, the widths the other panels use. Before, they were 440
  and 640, and the two read as narrower than the rest.

## 0.6.2

- A Codex pane that answers a message from another session now has
  that answer sent back to the session that asked. Before, Codex
  answered in its own pane only, and the asker never heard back.

## 0.6.1

Fixes for panes that switch between accounts when quota runs out.

- A pane whose conversation was sent to the background, or forked, is
  moved to another account with that conversation, not the one it
  left. Before, the pane came back to the conversation as it stood at
  the moment it was sent on, and everything since was out of view.
- A pane is told once that its account is about to run out, and told
  again only after the account has come back and runs low a second
  time. Before, the same notice could arrive several times in a row.
- A pane resting on an account one step from running out moves to one
  with room, and no pane is moved onto such an account. Before, a pane
  could stop work on a nearly spent account and stay there for hours.
- A key typed into the last column of a line is no longer drawn before
  the program echoes it.

## 0.6.0

The first signed and notarised release.
