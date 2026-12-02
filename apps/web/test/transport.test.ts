// the link's reading side over plain byte streams, without a relay:
// `bun test` in apps/web

import { expect, test } from "bun:test";

import { carry, MAX_QUEUED } from "../src/transport.ts";

// a grpcx DATA record holding one link data message
function record(body: Uint8Array): Uint8Array {
  const out = new Uint8Array(9 + 6 + body.length);
  const v = new DataView(out.buffer);
  v.setUint32(0, 5 + 6 + body.length);
  v.setUint32(4, 1);
  out[8] = 0x02;
  v.setUint32(10, 1 + body.length);
  out[14] = 0;
  out.set(body, 15);
  return out;
}

function numbered(i: number): Uint8Array {
  const b = new Uint8Array(4);
  new DataView(b.buffer).setUint32(0, i);
  return b;
}

const number = (m: Uint8Array) => new DataView(m.buffer, m.byteOffset, m.byteLength).getUint32(0);

function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

// a carrier that gives `chunks` one per read, each once it is there, then
// nothing more; `reads` counts the reads the link asked for
function carrier(chunks: (Uint8Array | Promise<Uint8Array>)[]) {
  const state = { reads: 0, closed: false };
  const readable = new ReadableStream<Uint8Array>(
    {
      async pull(c) {
        state.reads++;
        const next = chunks.shift();
        if (next) c.enqueue(await next);
        else await new Promise(() => {});
      },
    },
    { highWaterMark: 0 },
  );
  const writable = new WritableStream<Uint8Array>();
  const c = carry(readable.getReader(), writable.getWriter(), () => (state.closed = true));
  return { link: c.link, state };
}

const settle = () => new Promise((r) => setTimeout(r, 20));

test("messages split across chunks at every byte come out whole and in order", async () => {
  const bytes = concat([1, 2, 3, 4, 5].map((i) => record(numbered(i))));
  const { link } = carrier(Array.from(bytes, (b) => Uint8Array.of(b)));
  const got = [];
  for (let i = 0; i < 5; i++) got.push(number(await link.next()));
  expect(got).toEqual([1, 2, 3, 4, 5]);
});

test("once the page falls behind, nothing after the gap is handed out and reading stops", async () => {
  // past the cap by one, then more in the same chunk, and a later chunk that
  // comes once the page has read one message and so has room again
  const first = concat(Array.from({ length: MAX_QUEUED + 3 }, (_, i) => record(numbered(i))));
  let arrive = (_: Uint8Array) => {};
  const later = new Promise<Uint8Array>((r) => (arrive = r));
  const { link, state } = carrier([first, later]);
  await settle();
  expect(state.closed).toBe(true);
  expect(number(await link.next())).toBe(0);
  arrive(record(numbered(999999)));
  await settle();
  for (let i = 1; i < MAX_QUEUED; i++) expect(number(await link.next())).toBe(i);
  await expect(link.next()).rejects.toThrow("the page fell behind");
  await settle();
  expect(state.reads).toBe(1);
});
