# Going on with a helper's work

## More time

`HelperExtend {name, minutes}` / `marspot-peer helper extend NAME --minutes N`
gives a running helper more minutes in the same pane and conversation.

- A request from a pane is taken only from the pane that started the helper;
  any other pane is refused, with the reason. A request from a process that
  runs under no pane's shell (another terminal, a script, a scheduled job) is
  not checked this way: whoever can run `marspot-peer` there may extend it.
- Its budget is at most 360 minutes in all, start and extensions together.
  Past that the extension is refused, with how many minutes the helper has and
  how many can still be added.
- The helper is told once how many minutes were added and its new end time.
- The answer gives the minutes in all, the new end time (`ends_at`), the time
  left and whether the helper was told (`told`).

## The reminder before the end

Once, before its budget ends, the helper is told to write its handoff into
its result file: 10 minutes before the end, a sixth of a shorter budget,
never under 3 minutes. An extension sets the reminder again for the new end
time, so a helper extended after its reminder gets one more before the new
end; when that time has already passed, the extension's message carries it.
A helper in a container has no inbox and gets neither message.

## Going on in an earlier conversation

`resume` starts a helper in an earlier conversation instead of a new one, so
it keeps what it read:

- `resume: "NAME"` / `--resume=NAME`: the conversation of the helper of that
  name (its pane's name, or the `name` it was given), in the directory and on
  the account it last worked in, unless you give `cwd` or `profile`. An agent
  keeps its conversations by directory and account, so with another `cwd` or
  `profile` than the earlier helper's it will most likely not find the
  conversation. A value that is no helper's name is taken only when it is
  shaped as that agent's conversation ids (a uuid; `session_<uuid>` for
  kimi); otherwise it is refused with the names that are known. A helper
  still running is not taken over: send it the work, or extend it.
- `resume: "last"` / a bare `--resume`: the one helper of that agent that
  worked in `cwd`. With several it is refused, listing each one's name,
  conversation id and when it was last active: name one of them. With none,
  the newest conversation in `cwd`, as the agent finds it.

marspot keeps the 64 newest stopped helpers whose conversation it knows.
