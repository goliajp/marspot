#!/usr/bin/env bash
#
# Signing refusal, and the binaries install-local writes to
# binaries/current/ outside the layer swap (marspot-mail, marspot-remote,
# marspot-peer).
#
# Sourced by install-local.sh, which sets TARGET, TREE and SIGN_ID.  Run
# directly, it says whether two binaries are one build product:
#
#   bin/_install-current.sh same <a> <b>     # exit 0 when they are

# Signing is not advisory.  An adhoc binary costs the first-run amfid
# stall AND fails the csreq behind the Developer Tools grant, so the
# whole app loses its Gatekeeper exemption — every binary the user
# compiles then pays a scan.  Both used to be a WARN and an install
# that carried on regardless; a silent downgrade to adhoc is exactly
# the outcome nobody would have chosen if asked.  Refuse instead, and
# say what to do.  `MARSPOT_ALLOW_ADHOC=1` makes it a deliberate act.
adhoc_bail() {
  echo "" >&2
  echo "==> REFUSING to install adhoc-signed binaries." >&2
  echo "    $1" >&2
  echo "" >&2
  echo "    An adhoc binary stalls 30-60 s in amfid on first run, and does" >&2
  echo "    not satisfy the code requirement behind the Developer Tools" >&2
  echo "    grant — so everything you compile inside marspot pays a" >&2
  echo "    Gatekeeper scan on ITS first run too." >&2
  echo "" >&2
  if [[ -n "${SSH_CONNECTION:-}" ]]; then
    echo "    You are over ssh, where codesign cannot reach the login" >&2
    echo "    keychain (errSecInternalComponent, even though" >&2
    echo "    find-identity lists the cert).  Two ways out:" >&2
    echo "" >&2
    echo "      • from your workstation:  bin/install-remote.sh <host>" >&2
    echo "        (signs locally, ships a signed bundle; no private key" >&2
    echo "         and no keychain password ever leaves this machine)" >&2
    echo "      • or on that host, once:" >&2
    echo "          security unlock-keychain ~/Library/Keychains/login.keychain-db" >&2
  else
    echo "    Install a 'Developer ID Application' certificate, or set" >&2
    echo "    MARSPOT_SIGN_ID to the identity you want used." >&2
  fi
  echo "" >&2
  echo "    MARSPOT_ALLOW_ADHOC=1 proceeds anyway, knowing the above." >&2
  exit 1
}

# same_build A B: whether A and B are one build product.  Their bytes
# never match across installs: a Developer ID signature records when it
# was made.  So the signatures come off copies of both first; both have
# been signed by an install, so what is left is the same bytes for the
# same build.
same_build() {
  [[ -f "$1" && -f "$2" ]] || return 1
  local d r=0
  d="$(mktemp -d)"
  cp "$1" "$d/a"
  cp "$2" "$d/b"
  codesign --remove-signature "$d/a" 2>/dev/null || true
  codesign --remove-signature "$d/b" 2>/dev/null || true
  cmp -s "$d/a" "$d/b" || r=1
  rm -rf "${d:?}"
  return "$r"
}

# install_current NAME: sign target/release/NAME and write it to
# binaries/current/ when it is another build than the one there.  The
# shell looks there first.  `install` writes a new inode: a running one
# keeps the old file, and is started from the new one next time.
install_current() {
  local name="$1" out
  local new="$TARGET/$name" dest="$TREE/current/$name"
  if [[ ! -x "$new" ]]; then
    echo "==> $name not built (--no-build): left as it was"
    return 0
  fi
  if [[ -n "$SIGN_ID" ]] && ! out=$(codesign --force --sign "$SIGN_ID" --timestamp=none "$new" 2>&1); then
    echo "$out" | sed "s/^/    /" >&2
    [[ -n "${MARSPOT_ALLOW_ADHOC:-}" ]] || adhoc_bail "codesign failed for $name."
  fi
  mkdir -p "$TREE/current"
  if same_build "$new" "$dest"; then
    echo "==> binaries/current/$name unchanged"
  else
    install -m 0755 "$new" "$dest"
    xattr -c "$dest" 2>/dev/null || true
    echo "==> installed binaries/current/$name"
  fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  set -euo pipefail
  [[ "${1:-}" == same && $# -eq 3 ]] || { echo "usage: $0 same <a> <b>" >&2; exit 2; }
  same_build "$2" "$3"
fi
