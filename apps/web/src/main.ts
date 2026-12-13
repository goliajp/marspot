// the page: pair with a studio through the relay the pairing string
// names, then follow its panes and read one conversation at a time

import { Core } from "./core.js";
import { renderConvo } from "./convo.js";
import { device, hex } from "./device.js";
import type { Device } from "./device.js";
import type { Incoming, Pane } from "./model.js";
import { Conversation, Panes } from "./model.js";
import type { Studio } from "./pairing.js";
import { parsePairing, relayOrigin, relayProblem } from "./pairing.js";
import { pairingFailed, readable } from "./refusal.js";
import { Session } from "./session.js";
import { loadStudio, saveStudio } from "./stored.js";
import { renderTree } from "./tree.js";

function el<T extends HTMLElement>(id: string): T {
  const e = document.getElementById(id);
  if (!e) throw new Error(`#${id} is missing`);
  return e as T;
}

// the page connects to one origin only: the relay's.  The page's own
// policy allows any https origin until the pairing string names the relay;
// a second policy then narrows connections to it alone, and as policies
// only ever narrow, another relay needs the page loaded again
let pinned: string | null = null;

function pinRelay(origin: string): boolean {
  if (pinned !== null) return pinned === origin;
  const meta = document.createElement("meta");
  meta.httpEquiv = "Content-Security-Policy";
  meta.content = `connect-src ${origin}`;
  document.head.append(meta);
  pinned = origin;
  return true;
}

function status(text: string, state: string): void {
  el("status").textContent = text;
  document.body.dataset.state = state;
}

function shown(paired: boolean): void {
  el("pair").hidden = paired;
  el("main").hidden = !paired;
}

class App {
  private session: Session | null = null;
  private panes = new Panes();
  private convo: Conversation | null = null;
  private selection: { identity: string; session: string } | null = null;
  // the wasm core holds one handshake at a time: attempts run one after another
  private attempts: Promise<void> = Promise.resolve();

  constructor(
    private readonly core: Core,
    private readonly dev: Device,
  ) {}

  // `pairKey` pairs this device first; without it the studio must know it
  connect(studio: Studio, pairKey: Uint8Array<ArrayBuffer> | null): Promise<void> {
    const next = this.attempts.then(() => this.open(studio, pairKey));
    this.attempts = next.catch(() => {});
    return next;
  }

  private async open(studio: Studio, pairKey: Uint8Array<ArrayBuffer> | null): Promise<void> {
    this.drop();
    shown(false);
    status(pairKey ? "Pairing…" : "Connecting…", "connecting");
    const failed = (e: Error) => status(pairKey ? pairingFailed(e.message, loadStudio() !== null) : `Could not connect: ${readable(e.message)}`, "disconnected");
    let s: Session;
    try {
      s = await Session.connect(this.core, studio, this.dev, pairKey);
    } catch (e) {
      return failed(e as Error);
    }
    this.session = s;
    s.followPanes();
    const identity = hex(studio.identity);
    // the studio checks this device's proof, and a pairing's, only after the
    // handshake has left this side: the first record it seals says it let
    // the device in, and only then is the studio kept as paired, so a
    // refused pairing keeps nothing.  The studio enrols the device before
    // that record: if the connection drops in between, the studio has the
    // device and the page has no record.  A new pairing string then pairs
    // it again, as the studio lets a device that is in its table pair again
    // with the key it is recorded with
    let accepted = false;
    s.run((m) => {
      if (this.session !== s) return;
      if (!accepted) {
        accepted = true;
        saveStudio(studio);
        status(`Connected · this device ${hex(this.dev.id).slice(0, 8)}`, "connected");
        shown(true);
      }
      this.take(m, identity);
    }).catch((e: Error) => {
      if (this.session !== s) return;
      this.drop();
      shown(false);
      if (accepted) status(`Disconnected: ${readable(e.message)}. Connect again to continue.`, "disconnected");
      else failed(e);
    });
  }

  // Clear the disconnected data and remember which conversation to reopen.
  private drop(): void {
    this.session?.close();
    this.session = null;
    this.panes = new Panes();
    this.convo = null;
    el("tree").replaceChildren();
    el("msgs").replaceChildren();
    el("notice").textContent = "";
    el("convo-title").textContent = "Pick an agent pane";
    el("earlier").hidden = true;
    el("latest").hidden = true;
  }

  private take(m: Incoming, identity: string): void {
    if (m.t === "panes") {
      this.panes.apply(m);
      if (m.snapshot && !this.convo && this.selection) {
        const previous = this.selection;
        this.selection = null;
        if (previous.identity === identity) {
          const pane = [...this.panes.rows.values()].find((p) => p.session === previous.session);
          if (pane) return this.pick(pane, identity);
        }
      }
      this.drawTree(identity);
    } else if (m.t === "convo" && this.convo && m.session === this.convo.session) {
      this.convo.apply(m);
      this.drawConvo();
    } else if (m.t === "refused") {
      el("notice").textContent = `Your Mac said: ${m.text}`;
    }
  }

  private pick(p: Pane, identity: string): void {
    if (!this.session || !p.session || this.convo?.session === p.session) return;
    if (this.convo) this.session.unfollow(this.convo.session);
    this.selection = { identity, session: p.session };
    this.convo = new Conversation(p.session);
    el("convo-title").textContent = p.name || p.title;
    this.session.follow(p.session);
    this.drawTree(identity);
    this.drawConvo();
  }

  private drawTree(identity: string): void {
    renderTree(el("tree"), [...this.panes.rows.values()], this.convo?.session ?? null, (p) => this.pick(p, identity));
  }

  private drawConvo(): void {
    const c = this.convo;
    if (!c) return;
    renderConvo(el<HTMLOListElement>("msgs"), el<HTMLButtonElement>("earlier"), el<HTMLButtonElement>("latest"), c, {
      earlier: () => {
        const first = c.oldest();
        if (first !== null) this.session?.readBefore(c.session, first);
      },
      // following again starts over from a snapshot of the newest
      latest: () => this.session?.follow(c.session),
      expand: (seq) => this.session?.expand(c.session, seq),
    });
  }
}

async function boot(): Promise<void> {
  let violations = 0;
  document.addEventListener("securitypolicyviolation", () => {
    document.body.dataset.cspViolations = String(++violations);
  });
  const [core, dev] = await Promise.all([Core.load("core.wasm"), device()]);
  const app = new App(core, dev);
  const input = el<HTMLInputElement>("pairing");
  // a pairing link carries the string after `#pair=`, which no server sees
  if (location.hash.startsWith("#pair=")) {
    input.value = decodeURIComponent(location.hash.slice(6));
    history.replaceState(null, "", location.pathname + location.search);
  }
  const button = el<HTMLButtonElement>("connect");
  el("pair-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const target = chosen(input.value);
    if (typeof target === "string") return status(target, "unpaired");
    const why = relayProblem(target.studio);
    if (why) return status(why, "unpaired");
    if (!pinRelay(relayOrigin(target.studio))) return status("This pairing string names another relay: load the page again to use it", "unpaired");
    input.value = "";
    button.disabled = true;
    app
      .connect(target.studio, target.pairKey)
      .catch((e: Error) => status(`Could not connect: ${readable(e.message)}`, "disconnected"))
      .finally(() => (button.disabled = false));
  });
  status(loadStudio() ? "Not connected · paired with your Mac: Connect reaches it again" : "Not connected", "unpaired");
}

// what Connect reaches: the studio a pairing string names, always paired
// with it, or with no string the paired studio; or why it cannot.  A kept
// studio never stands in for a pasted string: the record may outlive the
// studio's entry for this device, and only the string can enrol it again
function chosen(text: string): { studio: Studio; pairKey: Uint8Array<ArrayBuffer> | null } | string {
  if (text.trim() === "") {
    const kept = loadStudio();
    return kept ? { studio: kept, pairKey: null } : "Paste the pairing string from your Mac";
  }
  const p = parsePairing(text);
  if (!p) return "That is not a pairing string";
  if (p.expires * 1000 < Date.now()) {
    const kept = loadStudio() ? ", or leave the field empty to reach the paired Mac" : "";
    return `This pairing string has expired: make a new one on your Mac${kept}`;
  }
  return { studio: { relay: p.relay, route: p.route, identity: p.identity }, pairKey: p.key };
}

boot().catch((e: Error) => status(`The page could not start: ${e.message}`, "broken"));
