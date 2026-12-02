// the wasm core: handshake steps, sealing and opening records, the wire codec

type Exports = {
  memory: WebAssembly.Memory;
  mr_input(len: number): number;
  mr_output(): number;
  mr_output_len(): number;
  mr_start(): number;
  mr_hello(): number;
  mr_finish(): number;
  mr_send_hello(): number;
  mr_send_subscribe(coll: number, hasCursor: number, epoch: bigint, rev: bigint): number;
  mr_send_unsubscribe(coll: number): number;
  mr_send_read(req: bigint, hasBefore: number, before: bigint, limit: number, hasExpand: number, expand: bigint): number;
  mr_recv(): number;
};

const ERRORS = [
  "",
  "malformed message",
  "no common protocol version",
  "not the studio this page was paired with",
  "bad signature",
  "bad MAC",
  "message 2 did not open",
  "replayed record",
  "record did not open",
  "too many streams",
  "counter space used up",
  "unknown error",
  "step out of order",
  "internal error",
];

export const PANES = 1;
export const CONVO = 2;

export type Pair = {
  key: Uint8Array<ArrayBuffer>;
  devicePublic: Uint8Array<ArrayBuffer>;
};

export type Cursor = {
  epoch: string;
  rev: string;
};

function concat(...parts: Uint8Array<ArrayBuffer>[]): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

// a transport message per part: `u32 big endian length | bytes`
function parts(buf: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer>[] {
  const out: Uint8Array<ArrayBuffer>[] = [];
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  for (let at = 0; at + 4 <= buf.length; ) {
    const n = view.getUint32(at);
    out.push(buf.slice(at + 4, at + 4 + n));
    at += 4 + n;
  }
  return out;
}

// the clock the core ages keys by, in milliseconds.  performance.now() stops
// while the machine sleeps, so a page that slept would keep sealing under a
// key the studio, awake all along, has retired; Date.now() counts sleep but
// jumps when the wall clock is set.  So: performance.now() plus the most the
// wall clock has run ahead of it since the clock was made, which is the time
// slept (a forward clock change counts too and only retires keys early).
// Both are measured from one fixed origin, so the two clocks' rounding does
// not add up from call to call, and the result never goes backwards.  A
// record refused anyway ends the connection and the page offers to connect
// again.
export function sleepCountingClock(perf: () => number = () => performance.now(), wall: () => number = () => Date.now()): () => number {
  const [p0, w0] = [perf(), wall()];
  let slept = 0;
  return () => {
    const [p, w] = [perf(), wall()];
    slept = Math.max(slept, w - w0 - (p - p0));
    return p + slept;
  };
}

export class Core {
  private constructor(private readonly x: Exports) {}

  static async load(url: string): Promise<Core> {
    const imports = { env: { mr_now: sleepCountingClock() } };
    const { instance } = await WebAssembly.instantiateStreaming(fetch(url), imports);
    return new Core(instance.exports as unknown as Exports);
  }

  private call(input: Uint8Array<ArrayBuffer>, f: () => number): Uint8Array<ArrayBuffer> {
    const at = this.x.mr_input(input.length);
    new Uint8Array(this.x.memory.buffer, at, input.length).set(input);
    const rc = f();
    if (rc !== 0) throw new Error(ERRORS[rc] ?? `core error ${rc}`);
    return new Uint8Array(this.x.memory.buffer, this.x.mr_output(), this.x.mr_output_len()).slice();
  }

  // message 1; with `pair`, a pairing handshake proving the pairing key
  // and sending the device's public key
  start(identity: Uint8Array<ArrayBuffer>, ephemeral: Uint8Array<ArrayBuffer>, nonce: Uint8Array<ArrayBuffer>, deviceId: Uint8Array<ArrayBuffer>, pair: Pair | null): Uint8Array<ArrayBuffer> {
    const mode = pair ? concat(Uint8Array.of(1), pair.key, pair.devicePublic) : Uint8Array.of(0);
    return this.call(concat(identity, ephemeral, nonce, mode, deviceId), () => this.x.mr_start());
  }

  hello(dh: Uint8Array<ArrayBuffer>, msg2: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
    return this.call(concat(dh, msg2), () => this.x.mr_hello());
  }

  finish(signature: Uint8Array<ArrayBuffer>): Uint8Array<ArrayBuffer> {
    return this.call(signature, () => this.x.mr_finish());
  }

  sayHello(): Uint8Array<ArrayBuffer>[] {
    return parts(this.call(new Uint8Array(0), () => this.x.mr_send_hello()));
  }

  subscribe(coll: number, session: string, cursor?: Cursor): Uint8Array<ArrayBuffer>[] {
    const [e, r] = cursor ? [BigInt(cursor.epoch), BigInt(cursor.rev)] : [0n, 0n];
    const input = new TextEncoder().encode(session);
    return parts(this.call(input, () => this.x.mr_send_subscribe(coll, cursor ? 1 : 0, e, r)));
  }

  unsubscribe(coll: number, session: string): Uint8Array<ArrayBuffer>[] {
    return parts(this.call(new TextEncoder().encode(session), () => this.x.mr_send_unsubscribe(coll)));
  }

  read(req: number, session: string, before: string | null, limit: number, expand: string | null): Uint8Array<ArrayBuffer>[] {
    const input = new TextEncoder().encode(session);
    const b = before === null ? 0n : BigInt(before);
    const e = expand === null ? 0n : BigInt(expand);
    return parts(this.call(input, () => this.x.mr_send_read(BigInt(req), before === null ? 0 : 1, b, limit, expand === null ? 0 : 1, e)));
  }

  // the message a transport message carried, as JSON; null for an end of stream
  recv(message: Uint8Array<ArrayBuffer>): unknown {
    const out = this.call(message, () => this.x.mr_recv());
    return out.length === 0 ? null : JSON.parse(new TextDecoder().decode(out));
  }
}
