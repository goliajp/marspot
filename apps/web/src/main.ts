// the page: pair with a studio through the relay the pairing string
// names, then follow its panes and read one conversation at a time

import { Core } from "./core.js";
import { renderConvo } from "./convo.js";
import { device, hex } from "./device.js";
import type { Device } from "./device.js";
import type { Incoming, Pane } from "./model.js";
import { Conversation, Panes } from "./model.js";
import type { Pairing } from "./pairing.js";
import { parsePairing, relayOrigin } from "./pairing.js";
import { Session } from "./session.js";
import { renderTree } from "./tree.js";

const PAIRING_KEY = "marspot.pairing";
// the identity key (hex) of the studio this device has paired with
const PAIRED_KEY = "marspot.paired";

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
  // the wasm core holds one handshake at a time: attempts run one after another
  private attempts: Promise<void> = Promise.resolve();

  constructor(
    private readonly core: Core,
    private readonly dev: Device,
  ) {}

  connect(p: Pairing, pair: boolean): Promise<void> {
    const next = this.attempts.then(() => this.open(p, pair));
    this.attempts = next.catch(() => {});
    return next;
  }

  private async open(p: Pairing, pair: boolean): Promise<void> {
    this.drop();
    status(pair ? "Pairing…" : "Connecting…", "connecting");
    const s = await Session.connect(this.core, p, this.dev, pair);
    this.session = s;
    status(`Connected · this device ${hex(this.dev.id).slice(0, 8)}`, "connected");
    shown(true);
    s.followPanes();
    let first = true;
    s.run((m) => {
      // the studio sends nothing unless it took the handshake, so a
      // pairing is done once anything comes
      if (first && pair) localStorage.setItem(PAIRED_KEY, hex(p.identity));
      first = false;
      this.take(m);
    }).catch((e: Error) => {
      if (this.session !== s) return;
      this.drop();
      shown(false);
      status(`Disconnected: ${e.message}. Connect again to continue.`, "disconnected");
    });
  }

  // forget the connection and everything shown from it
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

  private take(m: Incoming): void {
    if (m.t === "panes") {
      this.panes.apply(m);
      this.drawTree();
    } else if (m.t === "convo" && this.convo && m.session === this.convo.session) {
      this.convo.apply(m);
      this.drawConvo();
    } else if (m.t === "refused") {
      el("notice").textContent = `The studio said: ${m.text}`;
    }
  }

  private pick(p: Pane): void {
    if (!this.session || !p.session || this.convo?.session === p.session) return;
    if (this.convo) this.session.unfollow(this.convo.session);
    this.convo = new Conversation(p.session);
    el("convo-title").textContent = p.name || p.title;
    this.session.follow(p.session);
    this.drawTree();
    this.drawConvo();
  }

  private drawTree(): void {
    renderTree(el("tree"), [...this.panes.rows.values()], this.convo?.session ?? null, (p) => this.pick(p));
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
  input.value = localStorage.getItem(PAIRING_KEY) ?? "";
  // a pairing link carries the string after `#pair=`, which no server sees
  if (location.hash.startsWith("#pair=")) {
    input.value = decodeURIComponent(location.hash.slice(6));
    history.replaceState(null, "", location.pathname + location.search);
  }
  const button = el<HTMLButtonElement>("connect");
  el("pair-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const p = parsePairing(input.value);
    if (!p) return status("That is not a pairing string", "unpaired");
    if (!pinRelay(relayOrigin(p))) return status("This pairing string names another relay: load the page again to use it", "unpaired");
    const pair = localStorage.getItem(PAIRED_KEY) !== hex(p.identity);
    if (pair && p.expires * 1000 < Date.now()) return status("This pairing string has expired: make a new one on the studio", "unpaired");
    localStorage.setItem(PAIRING_KEY, input.value.trim());
    button.disabled = true;
    app
      .connect(p, pair)
      .catch((e: Error) => status(`Could not connect: ${e.message}`, "disconnected"))
      .finally(() => (button.disabled = false));
  });
  status("Not connected", "unpaired");
}

boot().catch((e: Error) => status(`The page could not start: ${e.message}`, "broken"));
