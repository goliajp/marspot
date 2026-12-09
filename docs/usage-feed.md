# Usage feeds

Marspot reads how much of each coding-agent account is used, and writes
what it read to one JSON file per agent. Marspot itself chooses accounts
from these files; other programs that want the readings can read them
too. This page is the format they can rely on.

## Where the files are

| agent | file |
|---|---|
| Claude Code | `~/Library/Application Support/marspot/usage/claude-usage.json` |
| Codex | `~/Library/Application Support/marspot/usage/codex-usage.json` |
| Gemini CLI | `~/Library/Application Support/marspot/usage/gemini-usage.json` |
| Kimi Code | `~/Library/Application Support/marspot/usage/kimi-usage.json` |

With `MARSPOT_STATE_DIR` set, the files are under `$MARSPOT_STATE_DIR/usage/`
instead. On a machine that ran a version from before the state directory
moved, `~/Library/Caches/marspot` is a symlink to the state directory,
so `~/Library/Caches/marspot/usage/<agent>-usage.json` reaches the same
files.

The Claude and Codex files are written on every pass, with an empty
`accounts` list on a machine without such accounts. The Gemini and Kimi
files are written only when the machine has at least one home for that
agent (`~/.gemini-profile-N`, `~/.kimi-profile-N`, or the agent's default
home). Other files in `usage/` belong to marspot and are not part of this
format.

## How they are written

- Every pass replaces each file whole: marspot writes a temporary file in
  the same directory and renames it over the old one, so a reader never
  sees half a file.
- A pass runs 10 seconds after marspot starts and then every 300 seconds.
  A number whose own read time (`as_of_5h`, `as_of_7d`, `as_of_month`,
  or `as_of` of a model limit) is less than 15 minutes old can be
  treated as fresh.
- Marspot only reads usage; it never sends a message, never refreshes or
  writes a login, and asks each account's usage endpoint at most once per
  pass. When a provider answers 429, marspot does not ask that account
  again before the time the provider gave (`Retry-After`, or 300 seconds
  when it gives none), and keeps the last good numbers meanwhile.
- No feed file carries an access token, a refresh token or an email address.

## Format

```json
{
  "version": 1,
  "generated_at": "2026-11-10T05:55:14+00:00",
  "accounts": [
    {
      "name": "Claude 1",
      "profile": 1,
      "account_id": "0b0b0b0b-1111-2222-3333-444444444444",
      "status": "allowed",
      "utilization_5h": 0.06,
      "utilization_7d": 0.42,
      "reset_5h": 1794300000,
      "reset_7d": 1794538799,
      "model_limits": [
        {"label": "Fable", "utilization": 0.91, "reset": 1794538799,
         "window_minutes": 10080, "severity": "critical", "is_active": false,
         "as_of": "2026-11-10T05:55:08+00:00"}
      ],
      "credits": {"enabled": false, "balance": null, "used": 0, "limit": null},
      "tier": "default_claude_max_20x",
      "collection": {"status": "ok", "until": null, "cli_renew": null},
      "collected_at": "2026-11-10T05:55:08+00:00",
      "as_of_5h": "2026-11-10T05:55:08+00:00",
      "as_of_7d": "2026-11-10T05:55:08+00:00",
      "next_read_at": "2026-11-10T06:00:14+00:00",
      "stored_resets": null,
      "login": {"expires_at": "2026-11-24T05:31:00+00:00",
                "access_expires_at": "2026-11-10T13:40:02+00:00",
                "last_refresh": null, "logged_in": true,
                "read_at": "2026-11-10T05:20:14+00:00"}
    }
  ]
}
```

### Rules for readers

- `version` is 1 for this format. A later version may add fields; skip any
  field you do not know. A field this page lists will not change meaning
  within version 1. A file without `version` was written by an older
  marspot (see [Older files](#older-files)).
- `null` means not known. It is never written for "nothing used": a
  window with nothing used is `0`, a window nobody read is `null`.
- Times named `*_at`, `until` and `generated_at` are UTC, ISO 8601 with an
  offset (`2026-11-10T05:55:14+00:00`). Window resets (`reset_5h`,
  `reset_7d`, `reset_month`, `model_limits[].reset`,
  `stored_resets.nearest_expiry`) are unix seconds.
- Utilizations are fractions from 0.0 to 1.0.

### File fields

| field | meaning |
|---|---|
| `version` | format version, `1` |
| `generated_at` | when marspot wrote this file |
| `accounts` | one object per account marspot asked about, has read, or whose login it could read, in no particular order. An account asked about and never read successfully has a row with every number `null`, `status` `unknown` (or `auth_error`, as below), and `collection` saying why (for example `token_expired` or `auth_failed`) |

### Account fields

| field | meaning |
|---|---|
| `name` | marspot's label for the account: `Claude 2`, or `Claude` for the default home |
| `profile` | the profile number: `2` for `~/.claude-profile-2`, `0` for the agent's default home |
| `account_id` | the provider's own id for the account, `null` when marspot has none (see below) |
| `status` | marspot's reading of the numbers: `allowed`, `rejected` (a window is used up, or the provider says the account is refused), `auth_error` (the provider refused the login twice, or a Claude login is not stored any more, see `collection`), `unknown` (nothing was read; a Claude account marspot never found a stored login for, as one that uses an API key, stays so) |
| `utilization_5h`, `reset_5h` | the five-hour window and when it resets |
| `utilization_7d`, `reset_7d` | the weekly window and when it resets |
| `utilization_month`, `reset_month` | the monthly allowance, present only where one was read |
| `model_limits` | per-model limits: `label`, `utilization`, `reset`, `window_minutes` (the window's length; `null` when it is not known), `severity`, `is_active`, `as_of` (when that limit was read) |
| `limits_as_of` | present only when the `model_limits` were read earlier than `collected_at` |
| `credits` | paid usage beyond the plan, see below |
| `tier` | the plan as the provider names it |
| `collection` | how the last attempt to read the account went, see below |
| `collected_at` | when marspot last read this account successfully; unchanged by failed attempts; `null` if it never has |
| `as_of_5h`, `as_of_7d`, `as_of_month` | when each window was read; `null` when the window is `null`. A successful read that does not return a window (a Codex plan not metered weekly, say) leaves the last value of that window in place, so its `as_of_*` is older than `collected_at`: judge how fresh a number is by its own `as_of_*`, not by `collected_at`. `as_of_month` is present only with `utilization_month`. A version 1 file written before these fields existed has none of them; there `collected_at` stands for every window |
| `next_read_at` | the earliest time marspot will ask this account's usage endpoint again; `null` when it does not ask |
| `stored_resets` | claimable stored resets: `available` (count) and `nearest_expiry`; `null` when not known |
| `login` | when a person has to log in again, see below. Every row has it; a file written before it existed has none |

### `collection`

The numbers always stay as the last good read left them. `collection`
says how the most recent attempt went.

| `status` | meaning |
|---|---|
| `ok` | the last attempt read the account |
| `rate_limited` | the provider said not to ask before `until` |
| `token_expired` | the login's token has run out; the agent's CLI renews it the next time it is used, and marspot waits for that. `cli_renew` is `pending`, or `rejected` when the provider turned down a token that had not run out yet and marspot waits for the CLI to write a new one |
| `auth_failed` | there is no login, or the provider refuses it: someone has to log in again. One refusal is not enough, since the CLI may be renewing its token at that moment: for Claude and Codex marspot reads the stored login again and asks once more 20 seconds later, and only a second refusal of the login stored then counts. A Claude login that two looks in a row, at least 20 seconds apart, find stored no more counts as well, refused before or not, if marspot had found one stored for that account before; at the first of them `collection` already says `auth_failed` and the account's `status` stays as it was. One that ran out does not count, nor does a keychain that is locked, fails or does not answer |
| `unreachable` | the attempt got no usable answer (network error, server error, a body marspot could not read, or a single refusal of the login that is not confirmed), or none was made because the stored login could not be read, as with a locked keychain |
| `not_collected` | marspot did not ask (see Gemini below) |

A reader should skip a `collection.status` it does not know.

### `login`

Dates of the account's login, read from the agent's CLI or the files it
keeps. Never a token.

| field | meaning |
|---|---|
| `expires_at` | the time by which a person has to log in again; renewals by the CLI do not move it. Claude: `loginExpiresAt` of `claude auth status --json`. Kimi: the expiry of the refresh token. Codex and Gemini: always `null`, their logins carry no such date |
| `access_expires_at` | when the short-lived token runs out. The CLI renews it by itself, so it needs no person |
| `last_refresh` | when the CLI last renewed the login: Codex's `last_refresh`; for Gemini and Kimi, when the CLI last wrote its login file; Claude `null` |
| `logged_in` | `true` or `false` when the CLI or its files say; `null` when not known (a Gemini home without a login file may keep its login in the keychain) |
| `read_at` | when these were read. Claude's are read by running `claude auth status`, at most once an hour per account, so its `read_at` can be up to an hour old (`access_expires_at` is read on every pass); the others are read on every pass |

#### When a login needs a person

Marspot marks an account whose login needs someone to log in again: its
profile badge on each pane and its card in the accounts panel turn to
the warning colour, or the problem colour, and a notice names the
account each time it becomes more urgent. A reader of the feed that
wants to show the same can use the same rules.

| agent | warning | problem |
|---|---|---|
| Claude, Kimi | `expires_at` is 3 days away or less | `expires_at` is 1 day away or less, or has passed |
| Codex | `last_refresh` is 21 days old or more | `last_refresh` is 28 days old or more, or `collection.status` is `auth_failed` |
| Gemini | `last_refresh` is 150 days old or more | `last_refresh` is 175 days old or more (Google drops a refresh token unused for six months) |
| any | | `logged_in` is `false` |

Codex renews its login when its access token, good for ten days, is
about to end, so three weeks without a renewal means the account has not
been used for that long; how long its refresh token lasts unused is not
published. A field that is `null` decides nothing.

### `credits`

| field | meaning |
|---|---|
| `enabled` | whether paid usage is on |
| `unlimited` | Codex: whether the balance is unlimited |
| `balance` | what is left: Codex credits, Kimi wallet amount, Claude `limit - used` |
| `used`, `limit`, `utilization` | Claude: extra usage spent this month, its monthly limit, and their ratio |
| `disabled_reason` | Claude: why extra usage is off |
| `unit` | what `balance` counts: `credits`, `usd` or `cny` |

`credits` may carry more fields; skip them.

## Per agent

| | Claude Code | Codex | Gemini CLI | Kimi Code |
|---|---|---|---|---|
| source | the OAuth usage endpoint the CLI's `/usage` screen calls | `codex app-server` (`account/read`, `account/rateLimits/read`) | none | the CLI's `/usages` endpoint |
| five hours, week | yes | yes, when the plan meters them | `null` | yes |
| per-model limits | weekly, per model | no | no | no |
| month | no | no | no | when the account has one |
| `credits` | extra usage | credit balance | `null` | paid wallet |
| `account_id` | `oauthAccount.accountUuid` from the profile's `.claude.json` | `tokens.account_id` from the home's `auth.json` | `null` | `user_id` from the CLI's `/me` endpoint, read once a day |
| `stored_resets` | `null` (not read) | from the app-server's reset credits | `null` | `{"available": 0, "nearest_expiry": null}` once the account has been read: Kimi has none |
| `token_expired` | yes | no: the app-server renews its own login | no | yes |
| `login.expires_at` | `claude auth status` | `null` | `null` | the refresh token's expiry |
| `login.access_expires_at` | the keychain login's `expiresAt` | the access token's expiry | `expiry_date` of `oauth_creds.json` | `expires_at` of the login file |

Gemini: marspot reads no usage for Gemini accounts. `gemini-usage.json`
lists one account per Gemini home with every number `null`, `status`
`unknown` and `collection.status` `not_collected`.

## Older files

A file without `version` comes from a marspot older than this format. It
has the same window fields, plus an `email` per account and no
`profile`, `account_id`, `collection`, `next_read_at` or
`stored_resets`. Marspot reads such a file once at start and rewrites it
in this format on its first pass.
