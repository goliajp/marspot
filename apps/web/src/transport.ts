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

import { CLOSED } from "./refusal.js";

export type Link = {
  send(message: Uint8Array<ArrayBuffer>): void;
  // the next message; rejects once the link is gone
  next(): Promise<Uint8Array<ArrayBuffer>>;
  close(): void;
};

// messages taken and not yet read, and their bytes; past either the page is
// not keeping up.  The bytes: 16 of the relay's 256 KiB stream windows, room
// for a largest message and many small ones behind it
export const MAX_QUEUED = 4096;
const MAX_QUEUED_BYTES = 16 * 256 * 1024;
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

// bytes as they came, read from the front: chunks are kept as they are and
// copied once, into the item taken
class Bytes {
  private chunks: Uint8Array[] = [];
  // chunks before this are consumed; the array is trimmed once they are half
  // of it, so taking from the front does not shift the whole array each time
  private head = 0;
  size = 0;

  push(b: Uint8Array): void {
    if (b.length === 0) return;
    this.chunks.push(b);
    this.size += b.length;
  }

  // the first `n` bytes, consumed, each piece handed on as it lies
  private each(n: number, f: (part: Uint8Array) => void): void {
    this.size -= n;
    while (n > 0) {
      const c = this.chunks[this.head];
      if (c.length <= n) {
        this.head++;
        f(c);
        n -= c.length;
      } else {
        f(c.subarray(0, n));
        this.chunks[this.head] = c.subarray(n);
        n = 0;
      }
    }
    if (this.head * 2 >= this.chunks.length) {
      this.chunks.splice(0, this.head);
      this.head = 0;
    }
  }

  // the first `n` bytes, copied and consumed
  take(n: number): Uint8Array<ArrayBuffer> {
    const out = new Uint8Array(n);
    let at = 0;
    this.each(n, (part) => {
      out.set(part, at);
      at += part.length;
    });
    return out;
  }

  // the first `n` bytes, not consumed
  peek(n: number): DataView {
    const out = new Uint8Array(n);
    let at = 0;
    for (let i = this.head; i < this.chunks.length && at < n; i++) {
      const c = this.chunks[i];
      const part = c.subarray(0, n - at);
      out.set(part, at);
      at += part.length;
    }
    return new DataView(out.buffer);
  }

  // the first `n` bytes moved to `to` without copying
  move(n: number, to: Bytes): void {
    this.each(n, (part) => to.push(part));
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
  let stream: WebTransportBidirectionalStream;
  try {
    stream = await wt.createBidirectionalStream();
  } catch (e) {
    wt.close();
    throw new Error(`the relay took no call (${e instanceof Error ? e.message : String(e)})`);
  }
  const c = carry(stream.readable.getReader(), stream.writable.getWriter(), () => wt.close());
  await c.write(
    frame(
      HEADERS,
      headerList([
        [":method", "POST"],
        [":scheme", "https"],
        [":path", "/marspot.relay.v1.Relay/Device"],
        [":authority", relay],
        ["content-type", "application/grpc+proto"],
        ["te", "trailers"],
        ["route", route],
      ]),
    ),
  );
  wt.closed.then(
    () => c.end("the relay connection closed"),
    () => c.end("the relay connection was lost"),
  );
  return c.link;
}

export type Carried = {
  link: Link;
  write(b: Uint8Array<ArrayBuffer>): Promise<void>;
  end(why: string): void;
};

// the link over a call's two byte streams, whatever carries them; `close`
// ends the carrier.  Messages are handed out in order until the link ends,
// and none after
export function carry(reader: ReadableStreamDefaultReader<Uint8Array>, writer: WritableStreamDefaultWriter<Uint8Array>, close: () => void): Carried {
  const queue: Uint8Array<ArrayBuffer>[] = [];
  let queued = 0;
  const waiting: { ok: (m: Uint8Array<ArrayBuffer>) => void; fail: (e: Error) => void }[] = [];
  let ended: Error | null = null;

  const end = (why: string) => {
    if (ended) return;
    ended = new Error(why);
    for (const w of waiting.splice(0)) w.fail(ended);
    close();
  };
  const write = (b: Uint8Array<ArrayBuffer>) => writer.write(b).catch(() => end("the relay connection ended"));
  const send = (kind: number, body: Uint8Array) => write(frame(DATA, linkMessage(kind, body)));

  const take = (m: Uint8Array<ArrayBuffer>) => {
    // past the end nothing more is handed out: a message after a gap would
    // read as if none were missing
    if (ended) return;
    const kind = m[0];
    const body = m.subarray(1);
    if (kind === LINK_PING) return send(LINK_PONG, body);
    if (kind !== LINK_DATA) return;
    const w = waiting.shift();
    if (w) return w.ok(body);
    if (queue.length >= MAX_QUEUED || queued + body.length > MAX_QUEUED_BYTES) {
      return end(`the page fell behind: ${queue.length} messages, ${queued} bytes not yet read`);
    }
    queue.push(body);
    queued += body.length;
  };

  const read = async () => {
    const records = new Bytes();
    const messages = new Bytes();
    while (!ended) {
      const { value, done } = await reader.read();
      if (done) return end("the relay ended the call");
      records.push(value);
      while (!ended && records.size >= 9) {
        const head = records.peek(9);
        const n = tooLarge(head.getUint32(0));
        if (n < 5) throw new Error("the relay sent a malformed record");
        if (records.size < 4 + n) break;
        records.take(9);
        const type = head.getUint8(8) & 0x7f;
        if (type === DATA) {
          records.move(n - 5, messages);
          while (!ended && messages.size >= 5) {
            const len = tooLarge(messages.peek(5).getUint32(1));
            if (messages.size < 5 + len) break;
            messages.take(5);
            take(messages.take(len));
          }
          continue;
        }
        const payload = records.take(n - 5);
        if (type !== TRAILERS && type !== HEADERS) continue;
        const h = readHeaders(payload);
        const code = h.get("grpc-status");
        if (code === "0") return end(CLOSED);
        if (code !== undefined) return end(statusText(h) || `the relay refused the call (${code})`);
      }
    }
  };

  read().catch((e: Error) => end(e.message));

  const link: Link = {
    send: (m) => void send(LINK_DATA, m),
    next: () => {
      const m = queue.shift();
      if (m) {
        queued -= m.length;
        return Promise.resolve(m);
      }
      if (ended) return Promise.reject(ended);
      return new Promise((ok, fail) => waiting.push({ ok, fail }));
    },
    close: () => {
      if (!ended) void write(frame(DATA | END, new Uint8Array(0)));
      end("closed");
    },
  };
  return { link, write, end };
}
