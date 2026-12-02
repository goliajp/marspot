// the conversation window and the core's clock, without a browser:
// `bun test` in apps/web

import { expect, test } from "bun:test";

import { sleepCountingClock } from "../src/core.ts";
import type { ConvoMsg, Message } from "../src/model.ts";
import { Conversation, KEEP } from "../src/model.ts";

function msg(seq: number, text = `m${seq}`): Message {
  return { seq: String(seq), role: "assistant", at: 0, text, tool: "", call_id: "", status: null, truncated: false, full_len: "0" };
}

function range(from: number, n: number): Message[] {
  return Array.from({ length: n }, (_, i) => msg(from + i));
}

function convo(kind: ConvoMsg["kind"], msgs: Message[], extra: Partial<ConvoMsg> = {}): ConvoMsg {
  return { t: "convo", kind, session: "s", msgs, ...extra };
}

const seqs = (c: Conversation) => [Number(c.msgs[0].seq), Number(c.msgs[c.msgs.length - 1].seq), c.msgs.length];

test("paging back past the cap moves the window back instead of cutting the page off", () => {
  const c = new Conversation("s");
  c.apply(convo("snapshot", range(1000, KEEP), { older: true }));
  expect(seqs(c)).toEqual([1000, 1499, KEEP]);

  c.apply(convo("page", range(950, 50), { older: true }));
  expect(c.oldest()).toBe("950");
  expect(seqs(c)).toEqual([950, 1449, KEEP]);
  expect(c.newer).toBe(true);

  c.apply(convo("page", range(900, 50), { older: true }));
  expect(c.oldest()).toBe("900");

  c.apply(convo("page", range(0, 900), { older: false }));
  expect(seqs(c)).toEqual([0, 499, KEEP]);
  expect(c.older).toBe(false);
});

test("while the window is back, new messages wait and held ones still update", () => {
  const c = new Conversation("s");
  c.apply(convo("snapshot", range(1000, KEEP), { older: true }));
  c.apply(convo("page", range(950, 50), { older: true }));
  c.apply(convo("delta", [msg(1500), msg(1000, "edited")]));
  expect(seqs(c)).toEqual([950, 1449, KEEP]);
  expect(c.msgs.find((m) => m.seq === "1000")?.text).toBe("edited");

  // following again gives a snapshot of the newest
  c.apply(convo("snapshot", range(1100, KEEP), { older: true }));
  expect(c.newer).toBe(false);
  c.apply(convo("delta", [msg(1600)]));
  expect(seqs(c)).toEqual([1101, 1600, KEEP]);
  expect(c.older).toBe(true);
});

test("a change to a message before the window leaves no gap; paging back reads it again", () => {
  const c = new Conversation("s");
  c.apply(convo("snapshot", range(1000, 10), { older: true }));
  c.apply(convo("delta", [msg(400, "changed"), msg(1010)]));
  expect(seqs(c)).toEqual([1000, 1010, 11]);
  expect(c.oldest()).toBe("1000");
  c.apply(convo("page", [msg(399), msg(400, "changed")].concat(range(401, 599)), { older: true }));
  expect(c.msgs.find((m) => m.seq === "400")?.text).toBe("changed");
  expect(c.oldest()).toBe("399");
});

test("the clock does not gather the two clocks' rounding from call to call", () => {
  let [p, w] = [0.4, 1_000_000];
  const now = sleepCountingClock(
    () => p,
    () => w,
  );
  // performance.now() has fractions, Date.now() whole milliseconds: each
  // step the wall clock looks 0.6 ms ahead and then 0.4 ms behind
  for (let i = 1; i <= 1000; i++) {
    p = 0.4 + i;
    w = 1_000_000 + i + (i % 2 ? 1 : 0);
    now();
  }
  expect(now() - p).toBeLessThanOrEqual(1);
});

test("the clock counts the time the wall clock ran ahead, never goes back", () => {
  let [p, w] = [0, 1_000_000];
  const now = sleepCountingClock(
    () => p,
    () => w,
  );
  expect(now()).toBe(0);
  [p, w] = [100, w + 100];
  expect(now()).toBe(100);
  // an hour asleep: the page's monotonic clock stood still
  w += 3_600_000;
  [p, w] = [150, w + 50];
  expect(now()).toBe(3_600_150);
  // the wall clock set back a day changes nothing
  w -= 86_400_000;
  p = 200;
  expect(now()).toBe(3_600_200);
});
