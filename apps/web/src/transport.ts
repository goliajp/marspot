// how the page reaches the studio: binary messages, in order, both ways.
// this is the one module that knows the carrier; today a WebSocket
// straight to the studio's remote process.

export type Link = {
  send(message: Uint8Array<ArrayBuffer>): void;
  // the next message; rejects once the link is gone
  next(): Promise<Uint8Array<ArrayBuffer>>;
  close(): void;
};

// messages taken and not yet read; past this the page is not keeping up
const MAX_QUEUED = 4096;

export function open(url: string): Promise<Link> {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.binaryType = "arraybuffer";
    const queue: Uint8Array<ArrayBuffer>[] = [];
    const waiting: { ok: (m: Uint8Array<ArrayBuffer>) => void; fail: (e: Error) => void }[] = [];
    let ended: Error | null = null;

    const end = (why: string) => {
      if (ended) return;
      ended = new Error(why);
      for (const w of waiting.splice(0)) w.fail(ended);
    };

    ws.onopen = () =>
      resolve({
        send: (m) => ws.send(m),
        next: () => {
          const m = queue.shift();
          if (m) return Promise.resolve(m);
          if (ended) return Promise.reject(ended);
          return new Promise((ok, fail) => waiting.push({ ok, fail }));
        },
        close: () => {
          end("closed");
          ws.close();
        },
      });
    ws.onmessage = (ev) => {
      if (!(ev.data instanceof ArrayBuffer)) return;
      const m = new Uint8Array(ev.data);
      const w = waiting.shift();
      if (w) return w.ok(m);
      if (queue.length >= MAX_QUEUED) {
        end("the page fell behind");
        ws.close();
        return;
      }
      queue.push(m);
    };
    ws.onerror = () => reject(new Error(`could not reach ${url}`));
    ws.onclose = () => end("the studio closed the connection");
  });
}
