// one connection to the studio: the end-to-end handshake, then the
// studio's messages handed on as they come

import { Core, CONVO, PANES } from "./core.js";
import type { Device } from "./device.js";
import { hex, sign } from "./device.js";
import type { Incoming } from "./model.js";
import type { Studio } from "./pairing.js";
import type { Link } from "./transport.js";
import { open } from "./transport.js";

// a page of conversation asks for this many messages
const PAGE = 50;

// an X25519 key for this handshake only, and its agreement with the studio's
// key in message 2
async function ephemeral(): Promise<{ publicKey: Uint8Array<ArrayBuffer>; dh: (m: Uint8Array<ArrayBuffer>) => Promise<Uint8Array<ArrayBuffer>> }> {
  const pair = (await crypto.subtle.generateKey({ name: "X25519" }, false, ["deriveBits"])) as CryptoKeyPair;
  return {
    publicKey: new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
    dh: async (m) => {
      const peer = await crypto.subtle.importKey("raw", m.slice(7, 39), { name: "X25519" }, false, []);
      return new Uint8Array(await crypto.subtle.deriveBits({ name: "X25519", public: peer }, pair.privateKey, 256));
    },
  };
}

export class Session {
  private req = 0;

  private constructor(
    private readonly core: Core,
    private readonly link: Link,
  ) {}

  // connect through the relay and prove who both sides are; the studio
  // sends nothing before the handshake is done.  A pairing key proves this
  // device may pair, so the studio records it
  static async connect(core: Core, studio: Studio, dev: Device, pairKey: Uint8Array<ArrayBuffer> | null): Promise<Session> {
    const link = await open(studio.relay, hex(studio.route));
    try {
      const eph = await ephemeral();
      const nonce = crypto.getRandomValues(new Uint8Array(32));
      const proof = pairKey ? { key: pairKey, devicePublic: dev.publicKey } : null;
      link.send(core.start(studio.identity, eph.publicKey, nonce, dev.id, proof));
      const msg2 = await link.next();
      const challenge = core.hello(await eph.dh(msg2), msg2);
      link.send(core.finish(await sign(dev, challenge)));
      const s = new Session(core, link);
      s.send(core.sayHello());
      return s;
    } catch (e) {
      link.close();
      throw e;
    }
  }

  private send(parts: Uint8Array<ArrayBuffer>[]): void {
    for (const p of parts) this.link.send(p);
  }

  // the studio's messages until the connection ends; a record the core
  // refuses ends the stream it came on, so the connection is closed too
  async run(on: (m: Incoming) => void): Promise<never> {
    try {
      for (;;) {
        const m = this.core.recv(await this.link.next());
        if (m !== null) on(m as Incoming);
      }
    } catch (e) {
      this.link.close();
      throw e;
    }
  }

  followPanes(): void {
    this.send(this.core.subscribe(PANES, ""));
  }

  follow(session: string): void {
    this.send(this.core.subscribe(CONVO, session));
  }

  unfollow(session: string): void {
    this.send(this.core.unsubscribe(CONVO, session));
  }

  // a page before `before`
  readBefore(session: string, before: string): void {
    this.send(this.core.read(++this.req, session, before, PAGE, null));
  }

  // one message in full
  expand(session: string, seq: string): void {
    this.send(this.core.read(++this.req, session, null, 1, seq));
  }

  close(): void {
    this.link.close();
  }
}
