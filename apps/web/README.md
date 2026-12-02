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

The page reaches the studio through the relay (`marspot-relay`) over
WebTransport; the studio's remote process keeps a connection to the same
relay. The relay passes sealed messages between the two and can read none
of them.

1. Switch remote access on in the studio's settings (`remote_enabled =
   true`, `remote_relay = "<relay host:port>"`).
2. On the studio, make a pairing string: `marspot-remote pair --dir
   <state dir>/remote --relay <relay host:port as devices reach it>`. It
   is good for five minutes and pairs one device.
3. Open the page, enter the pairing string and press Connect, or open the
   page at `…/#pair=<pairing string>`. The first connection pairs this
   browser: the studio enters it in its device table, and the page keeps
   the studio's address and identity (never the pairing key) once the
   studio has let it in. Later, press Connect with the field empty to
   connect as the paired device. A pasted string always pairs; if the
   studio no longer knows this browser, or the page lost its record,
   pair it again with a new string. The studio refuses a pairing string
   that has expired, was used already or was replaced by a newer one,
   and refuses this browser if its device table holds the browser's id
   under another key or the table is full; the page says which, and
   when it still keeps a paired studio, that Connect with the field
   empty reaches it. A string is used once: by the device it pairs, or
   by a refusal for another key or a full table, after which the
   studio needs a new one.
4. Pick an agent pane in the tree to read its conversation; **Earlier
   messages** reads further back.

Once the page has a pairing string it connects only to that string's
relay; to use another relay, load the page again.

## Test

`apps/web/bin/test-browser.sh` runs the page in headless Chromium through a
real `marspot-relay` against a real `marspot-remote` that serves a recorded
Claude Code session, and checks that the page pairs, shows the panes and the
whole conversation in order, and reaches no origin but the relay's.
