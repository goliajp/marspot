# Marspot web client

Read a studio's panes and agent conversations from a browser. The page talks
to the studio's remote process (`marspot-remote`) over an end-to-end
encrypted channel: the studio proves its identity key, the browser proves a
device key it made and cannot export, and every message after that is sealed
with ChaCha20-Poly1305. This version is read-only.

## Build

Needs [bun](https://bun.sh), cargo with the `wasm32-unknown-unknown` target,
and a clang that builds for wasm32 (on macOS: `brew install llvm`).

```sh
apps/web/bin/build.sh
```

The page is in `apps/web/dist`: `index.html`, `app.css`, `js/*.js` and the
wasm core `core.wasm`. Serve it from any static server; `.wasm` must be served
as `application/wasm`.

## Use

1. Switch remote access on in the studio's settings (`remote_enabled = true`,
   `remote_listen = "127.0.0.1:<port>"`). The remote process writes its
   identity key to `remote/identity.pub` and where it listens to
   `remote/listen` in the state directory.
2. Allow the page's address in the same settings:
   `remote_origins = "http://127.0.0.1:<page port>"` (the page's scheme, host
   and port; several are separated by commas).
3. Open the page. It shows a line for this browser; append it to the studio's
   `remote/devices.tsv`.
4. Enter the pairing string `marspot1:<contents of identity.pub>@<contents of
   listen>` and press Connect.
5. Pick an agent pane in the tree to read its conversation; **Earlier
   messages** reads further back.

## Test

`apps/web/bin/test-browser.sh` runs the page in headless Chromium against a
real `marspot-remote` that serves a recorded Claude Code session, and checks
that the page shows the panes and the whole conversation in order.
