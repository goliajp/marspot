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
    status(pairKey ? "Pairing…" : "Connecting…", "connecting");
    const s = await Session.connect(this.core, studio, this.dev, pairKey);
    // the studio's reply is verified: kept now, not at its first message, so
    // a connection lost before anything arrives can be made again without
    // the pairing key
    saveStudio(studio);
    this.session = s;
    status(`Connected · this device ${hex(this.dev.id).slice(0, 8)}`, "connected");
    shown(true);
    s.followPanes();
    s.run((m) => this.take(m)).catch((e: Error) => {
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
      .catch((e: Error) => status(`Could not connect: ${e.message}`, "disconnected"))
      .finally(() => (button.disabled = false));
  });
  status(loadStudio() ? "Not connected · paired with a studio: Connect reaches it again" : "Not connected", "unpaired");
}

// what Connect reaches: the studio a pairing string names, paired first
// unless this device already is, or with no string the paired studio; or
// why it cannot
function chosen(text: string): { studio: Studio; pairKey: Uint8Array<ArrayBuffer> | null } | string {
  const kept = loadStudio();
  if (text.trim() === "") return kept ? { studio: kept, pairKey: null } : "Paste the pairing string from the studio";
  const p = parsePairing(text);
  if (!p) return "That is not a pairing string";
  const studio: Studio = { relay: p.relay, route: p.route, identity: p.identity };
  if (kept && hex(kept.identity) === hex(p.identity)) return { studio, pairKey: null };
  if (p.expires * 1000 < Date.now()) return "This pairing string has expired: make a new one on the studio";
  return { studio, pairKey: p.key };
}

boot().catch((e: Error) => status(`The page could not start: ${e.message}`, "broken"));
