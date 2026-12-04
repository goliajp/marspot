# Stand-in logins for the window suites, sourced.
#
#   standin_login <claude|codex|gemini|kimi> <account dir>
#
# writes into <account dir> (CLAUDE_CONFIG_DIR, CODEX_HOME,
# GEMINI_CLI_HOME or KIMI_CODE_HOME of a test's own HOME) the file the
# agent's CLI writes when someone logs in, so marspot counts that account
# as signed in: offers it in menus and picks it for helpers.  Every value
# is fake and shaped like no real token.
#
# Each file is read back with the same keys marspot's readers use
# (plugins/usage/signed_in.rs and login_read.rs, email_in_text of
# marspot-usage-claude); a file they would not take fails the call.
# This check is a copy of those rules in the script, not the readers
# themselves: when a reader changes, change it here too.

STANDIN_TOKEN="e2e-standin-not-a-token"

standin_login() { # agent, account dir
  local agent=$1 dir=$2 n
  n=${dir##*-}
  [[ $n =~ ^[0-9]+$ ]] || n=0
  case $agent in
    claude)
      mkdir -p "$dir"
      printf '{\n  "oauthAccount": {\n    "accountUuid": "standin-p%s",\n    "emailAddress": "standin-p%s@example.invalid"\n  }\n}\n' "$n" "$n" \
        > "$dir/.claude.json" ;;
    codex)
      mkdir -p "$dir"
      printf '{"tokens":{"refresh_token":"%s"}}\n' "$STANDIN_TOKEN" > "$dir/auth.json" ;;
    gemini)
      mkdir -p "$dir/.gemini"
      printf '{"refresh_token":"%s"}\n' "$STANDIN_TOKEN" > "$dir/.gemini/oauth_creds.json" ;;
    kimi)
      mkdir -p "$dir/credentials"
      printf '{"access_token":"%s","refresh_token":"%s","expires_at":4102444800,"scope":"","token_type":"Bearer","expires_in":900}\n' \
        "$STANDIN_TOKEN" "$STANDIN_TOKEN" > "$dir/credentials/kimi-code.json" ;;
    *)
      echo "standin_login: no such agent: $agent" >&2
      return 2 ;;
  esac
  standin_login_check "$agent" "$dir"
}

# Whether <account dir> holds a login marspot's readers take, by their
# rules; says which and why not on stderr when it does not.
standin_login_check() { # agent, account dir
  python3 - "$1" "$2" <<'PY'
import json, os, re, sys

agent, home = sys.argv[1:]

def load(path):
    # codex's, gemini's and kimi's readers open with O_NOFOLLOW: a link is no login
    try:
        with open(os.open(path, os.O_RDONLY | os.O_NOFOLLOW)) as f:
            return json.load(f)
    except (OSError, ValueError):
        return None

def filled(v, key):
    return isinstance(v, dict) and isinstance(v.get(key), str) and v[key] != ""

def claude():
    # email_in_text: the first quoted value after "emailAddress" past
    # "oauthAccount"; email_in reads through a link
    try:
        with open(os.path.join(home, ".claude.json")) as f:
            body = f.read()
    except (OSError, ValueError):
        return False
    at = body.find('"oauthAccount"')
    return at >= 0 and re.search(r'"emailAddress"[^"]*"[^"]*"', body[at:]) is not None

def codex():
    # login_read::codex: tokens.refresh_token or OPENAI_API_KEY, not empty
    v = load(os.path.join(home, "auth.json"))
    if not isinstance(v, dict):
        return False
    return filled(v.get("tokens"), "refresh_token") or filled(v, "OPENAI_API_KEY")

def gemini():
    # login_read::gemini: .gemini/oauth_creds.json with a refresh_token
    return filled(load(os.path.join(home, ".gemini", "oauth_creds.json")), "refresh_token")

def kimi():
    # login_read::kimi on the default slot; an oauth key in config.toml
    # names another slot, which a stand-in never writes
    try:
        if '[providers."managed:kimi-code".oauth]' in open(os.path.join(home, "config.toml")).read():
            return False
    except OSError:
        pass
    return filled(load(os.path.join(home, "credentials", "kimi-code.json")), "refresh_token")

if not {"claude": claude, "codex": codex, "gemini": gemini, "kimi": kimi}[agent]():
    print(f"FAIL: stand-in login for {agent} not recognised by who() in {home}; the reader changed, "
          "update bin/_e2e-standin-login.sh to match it", file=sys.stderr)
    sys.exit(1)
PY
}
