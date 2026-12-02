// the page: pair with a studio, then follow its panes and read one
// conversation at a time

import { Core } from "./core.js";
import { renderConvo } from "./convo.js";
import { device, deviceLine, hex, unhex } from "./device.js";
import type { Device } from "./device.js";
import type { Incoming, Pane } from "./model.js";
import { Conversation, Panes } from "./model.js";
import type { Pairing } from "./session.js";
import { Session } from "./session.js";
import { renderTree } from "./tree.js";

const PAIRING_KEY = "marspot.pairing";

function el<T extends HTMLElement>(id: string): T {
  const e = document.getElementById(id);
  if (!e) throw new Error(`#${id} is missing`);
  return e as T;
}

// `marspot1:<studio identity, 64 hex digits>@<host:port>`
export function parsePairing(s: string): Pairing | null {
  const m = /^marspot1:([0-9a-f]{64})@([A-Za-z0-9.\-]+|\[[0-9a-f:]+\]):(\d{1,5})$/i.exec(s.trim());
  const identity = m ? unhex(m[1]) : null;
  if (!m || !identity) return null;
  return { identity, url: `ws://${m[2]}:${m[3]}/` };
}

function status(text: string, state: string): void {
  el("status").textContent = text;
  document.body.dataset.state = state;
}

class App {
  private session: Session | null = null;
  private panes = new Panes();
  private convo: Conversation | null = null;

  constructor(
    private readonly core: Core,
    private readonly dev: Device,
  ) {}

  async connect(p: Pairing): Promise<void> {
    status("Connecting…", "connecting");
    const s = await Session.connect(this.core, p, this.dev);
    this.session = s;
    status(`Connected · this device ${hex(this.dev.id).slice(0, 8)}`, "connected");
    el("pair").hidden = true;
    el("main").hidden = false;
    s.followPanes();
    s.run((m) => this.take(m)).catch((e: Error) => {
      this.session = null;
      status(`Disconnected: ${e.message}`, "disconnected");
    });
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
    renderConvo(el<HTMLOListElement>("msgs"), el<HTMLButtonElement>("earlier"), c, {
      earlier: () => {
        const first = c.oldest();
        if (first !== null) this.session?.readBefore(c.session, first);
      },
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
  el("device-line").textContent = deviceLine(dev);
  const input = el<HTMLInputElement>("pairing");
  input.value = localStorage.getItem(PAIRING_KEY) ?? "";
  el("pair-form").addEventListener("submit", (ev) => {
    ev.preventDefault();
    const p = parsePairing(input.value);
    if (!p) return status("That is not a pairing string", "unpaired");
    localStorage.setItem(PAIRING_KEY, input.value.trim());
    app.connect(p).catch((e: Error) => status(`Could not connect: ${e.message}`, "disconnected"));
  });
  status("Not connected", "unpaired");
}

boot().catch((e: Error) => status(`The page could not start: ${e.message}`, "broken"));
