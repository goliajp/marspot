// how the page reaches the studio: binary messages, in order, both ways.
// this is the one module that knows the carrier: a WebTransport session to
// the relay, and in it one grpcx streaming call, `marspot.relay.v1.Relay`
// `Device`, naming the studio's route.  The relay joins it to the studio's
// call and forwards each message unchanged; it sees only sealed records.
//
// on the WebTransport stream every grpcx frame is a record
// `u32 BE length | stream id u32 BE | type u8 | payload`; a DATA payload
// carries the call's messages as `0 | u32 BE length | message`, and each
// message is a link message: a kind byte (data, ping, pong) and its body.

export type Link = {
  send(message: Uint8Array<ArrayBuffer>): void;
  // the next message; rejects once the link is gone
  next(): Promise<Uint8Array<ArrayBuffer>>;
  close(): void;
};

// messages taken and not yet read; past this the page is not keeping up
const MAX_QUEUED = 4096;
// the largest link message the relay forwards, and so the largest taken
const MAX_MESSAGE = 1024 * 1024 + 64;

const CALL = 1;
const HEADERS = 0x01;
const DATA = 0x02;
const TRAILERS = 0x03;
const END = 0x80;
const LINK_DATA = 0;
const LINK_PING = 1;
const LINK_PONG = 2;

const utf8 = new TextEncoder();

function frame(type: number, payload: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(9 + payload.length);
  const v = new DataView(out.buffer);
  v.setUint32(0, 5 + payload.length);
  v.setUint32(4, CALL);
  out[8] = type;
  out.set(payload, 9);
  return out;
}

function headerList(pairs: [string, string][]): Uint8Array {
  const parts = pairs.flat().map((s) => utf8.encode(s));
  const out = new Uint8Array(parts.reduce((n, p) => n + 2 + p.length, 0));
  const v = new DataView(out.buffer);
  let at = 0;
  for (const p of parts) {
    v.setUint16(at, p.length);
    out.set(p, at + 2);
    at += 2 + p.length;
  }
  return out;
}

function readHeaders(b: Uint8Array): Map<string, string> {
  const v = new DataView(b.buffer, b.byteOffset, b.byteLength);
  const out = new Map<string, string>();
  const text = new TextDecoder();
  for (let at = 0; at + 2 <= b.length; ) {
    const nl = v.getUint16(at);
    const name = text.decode(b.subarray(at + 2, at + 2 + nl));
    const vl = at + 4 + nl <= b.length ? v.getUint16(at + 2 + nl) : 0;
    out.set(name, text.decode(b.subarray(at + 4 + nl, at + 4 + nl + vl)));
    at += 4 + nl + vl;
  }
  return out;
}

// grpc-message is percent-encoded
function statusText(h: Map<string, string>): string {
  const m = h.get("grpc-message") ?? "";
  try {
    return decodeURIComponent(m);
  } catch {
    return m;
  }
}

function linkMessage(kind: number, body: Uint8Array): Uint8Array<ArrayBuffer> {
  const out = new Uint8Array(6 + body.length);
  new DataView(out.buffer).setUint32(1, 1 + body.length);
  out[5] = kind;
  out.set(body, 6);
  return out;
}

// a growing byte buffer, read from the front
class Bytes {
  private buf = new Uint8Array(0);

  push(b: Uint8Array): void {
    const out = new Uint8Array(this.buf.length + b.length);
    out.set(this.buf);
    out.set(b, this.buf.length);
    this.buf = out;
  }

  // the next `n`-byte item after a `head`-byte prefix that gives `n`
  take(head: number, size: (v: DataView) => number): Uint8Array<ArrayBuffer> | null {
    if (this.buf.length < head) return null;
    const n = size(new DataView(this.buf.buffer, this.buf.byteOffset, head));
    if (this.buf.length < head + n) return null;
    const item = this.buf.slice(head, head + n);
    this.buf = this.buf.subarray(head + n);
    return item;
  }
}

function tooLarge(n: number): number {
  if (n > MAX_MESSAGE + 16) throw new Error("the relay sent a message over the cap");
  return n;
}

// call the studio on `route` (hex) through the relay at `relay` (host:port)
export async function open(relay: string, route: string): Promise<Link> {
  const wt = new WebTransport(`https://${relay}/grpcx`);
  try {
    await wt.ready;
  } catch (e) {
    throw new Error(`could not reach the relay at ${relay} (${e instanceof Error ? e.message : String(e)})`);
  }
  const stream = await wt.createBidirectionalStream();
  const writer = stream.writable.getWriter();
  const reader = stream.readable.getReader();
  const queue: Uint8Array<ArrayBuffer>[] = [];
  const waiting: { ok: (m: Uint8Array<ArrayBuffer>) => void; fail: (e: Error) => void }[] = [];
  let ended: Error | null = null;

  const end = (why: string) => {
    if (ended) return;
    ended = new Error(why);
    for (const w of waiting.splice(0)) w.fail(ended);
    wt.close();
  };
  const write = (b: Uint8Array<ArrayBuffer>) => writer.write(b).catch(() => end("the relay connection ended"));
  const send = (kind: number, body: Uint8Array) => write(frame(DATA, linkMessage(kind, body)));

  const take = (m: Uint8Array<ArrayBuffer>) => {
    const kind = m[0];
    const body = m.slice(1);
    if (kind === LINK_PING) return send(LINK_PONG, body);
    if (kind !== LINK_DATA) return;
    const w = waiting.shift();
    if (w) return w.ok(body);
    if (queue.length >= MAX_QUEUED) return end("the page fell behind");
    queue.push(body);
  };

  const read = async () => {
    const records = new Bytes();
    const messages = new Bytes();
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return end("the relay ended the call");
      records.push(value);
      for (let r; (r = records.take(4, (v) => tooLarge(v.getUint32(0)))); ) {
        const type = r[4] & 0x7f;
        const payload = r.subarray(5);
        if (type === DATA) {
          messages.push(payload);
          for (let m; (m = messages.take(5, (v) => tooLarge(v.getUint32(1)))); ) take(m);
        } else if (type === TRAILERS || type === HEADERS) {
          const h = readHeaders(payload);
          const code = h.get("grpc-status");
          if (code === "0") return end("the studio closed the connection");
          if (code !== undefined) return end(statusText(h) || `the relay refused the call (${code})`);
        }
      }
    }
  };

  const path = "/marspot.relay.v1.Relay/Device";
  await write(
    frame(
      HEADERS,
      headerList([
        [":method", "POST"],
        [":scheme", "https"],
        [":path", path],
        [":authority", relay],
        ["content-type", "application/grpc+proto"],
        ["te", "trailers"],
        ["route", route],
      ]),
    ),
  );
  read().catch((e: Error) => end(e.message));
  wt.closed.then(
    () => end("the relay connection closed"),
    () => end("the relay connection was lost"),
  );

  return {
    send: (m) => void send(LINK_DATA, m),
    next: () => {
      const m = queue.shift();
      if (m) return Promise.resolve(m);
      if (ended) return Promise.reject(ended);
      return new Promise((ok, fail) => waiting.push({ ok, fail }));
    },
    close: () => {
      if (!ended) void write(frame(DATA | END, new Uint8Array(0)));
      end("closed");
    },
  };
}
