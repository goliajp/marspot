# Stand-in logins for the window suites, sourced.
#
#   standin_login <claude|codex|gemini|kimi> <account dir>
#
# writes into <account dir> (CLAUDE_CONFIG_DIR, CODEX_HOME,
# GEMINI_CLI_HOME or KIMI_CODE_HOME of a test's own HOME) the files the
# agent's CLI writes when someone logs in, so marspot counts that account
# as signed in: offers it in menus and picks it for helpers.  Every value
# is fake and shaped like no real token.
#
# Each login is then checked with `marspot-shell --signed-in`, the
# product's own listing, from $DEV_TARGET (bin/_dev-sandbox.sh); a file
# it would not take fails the call.

STANDIN_TOKEN="e2e-standin-not-a-token"

standin_login() { # agent, account dir
  local agent=$1 dir=$2 n
  n=${dir##*-}
  [[ $n =~ ^[0-9]+$ ]] || n=0
  case $agent in
    claude)
      mkdir -p "$dir"
      printf '{\n  "oauthAccount": {\n    "accountUuid": "standin-p%s",\n    "emailAddress": "standin-p%s@example.invalid"\n  }\n}\n' "$n" "$n" \
        > "$dir/.claude.json"
      # the address alone is a login still in progress: the CLI stores
      # the login itself in the keychain, or in this file where it has
      # none; a sandbox home has no keychain entry for the profile
      printf '{"claudeAiOauth":{"accessToken":"%s","refreshToken":"%s","expiresAt":4102444800000}}\n' \
        "$STANDIN_TOKEN" "$STANDIN_TOKEN" > "$dir/.credentials.json"
      chmod 600 "$dir/.credentials.json" ;;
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

# Whether marspot counts <account dir> as signed in: the shell's own
# listing, run on the home the directory sits in, names it.  The home is
# the directory's parent, so an account kept in the home itself (gemini's
# account 0) or a default ~/.codex with no numbered profile link to it is
# not covered; no caller passes either.
standin_login_check() { # agent, account dir
  local agent=$1 dir=$2 want a d listing
  want="$(cd "$dir" && pwd -P)" || return 1
  listing="$(HOME="${dir%/*}" "${DEV_TARGET:?}/marspot-shell" --signed-in)" || {
    echo "FAIL: marspot-shell --signed-in exited $? for the stand-in $agent login in $dir" >&2
    return 1
  }
  while IFS=$'\t' read -r a _ _ d; do
    [[ $a == "$agent" && "$(cd "$d" 2>/dev/null && pwd -P)" == "$want" ]] && return 0
  done <<< "$listing"
  echo "FAIL: marspot-shell --signed-in does not list the stand-in $agent login in $dir" >&2
  return 1
}
