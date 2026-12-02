// what the page holds of the studio: the pane rows, and the conversation
// being read, kept as the studio sends them

import type { Cursor } from "./core.js";

export type Pane = {
  id: number;
  window: number;
  parent: number | null;
  order: number;
  name: string;
  title: string;
  kind: "shell" | "agent" | "shadow" | "other";
  agent: string;
  state: string;
  reason: string;
  session: string;
};

export type Message = {
  seq: string;
  role: "user" | "assistant" | "tool_call" | "tool_result" | "notice";
  at: number;
  text: string;
  tool: string;
  call_id: string;
  status: string | null;
  truncated: boolean;
  full_len: string;
};

export type PanesMsg = { t: "panes"; snapshot: boolean; cursor: Cursor; rows: Pane[]; gone: number[] };
export type ConvoMsg = {
  t: "convo";
  kind: "snapshot" | "delta" | "page";
  session: string;
  cursor?: Cursor | null;
  older?: boolean;
  expanded?: boolean;
  req?: string;
  msgs: Message[];
};
export type Refused = { t: "refused"; req: string; code: number; text: string };
export type Incoming = PanesMsg | ConvoMsg | Refused | { t: "hello" | "unknown" };

// messages one conversation keeps; older ones are read again on demand
export const KEEP = 500;

export class Panes {
  rows = new Map<number, Pane>();
  cursor: Cursor | null = null;

  apply(m: PanesMsg): void {
    if (m.snapshot) this.rows.clear();
    for (const r of m.rows) this.rows.set(r.id, r);
    for (const g of m.gone) this.rows.delete(g);
    this.cursor = m.cursor;
  }
}

function bySeq(a: Message, b: Message): number {
  const d = BigInt(a.seq) - BigInt(b.seq);
  return d < 0n ? -1 : d > 0n ? 1 : 0;
}

// the held messages are a window of at most KEEP: reading live it keeps the
// newest and drops the oldest; paging back it keeps the oldest and drops the
// newest, and new messages wait until the reader jumps back to the latest
export class Conversation {
  msgs: Message[] = [];
  // messages before the window exist
  older = false;
  // messages after the window exist; deltas are not held until a new snapshot
  newer = false;
  cursor: Cursor | null = null;

  constructor(readonly session: string) {}

  // a change to a message before the window is not held: held alone it
  // would leave a gap before the window that paging back reads past; the
  // page that reaches it reads the changed message again
  private merge(incoming: Message[], back: boolean): void {
    const at = new Map(this.msgs.map((m, i) => [m.seq, i]));
    const [first, last] = [this.msgs[0], this.msgs[this.msgs.length - 1]];
    for (const m of incoming) {
      const i = at.get(m.seq);
      if (i !== undefined) this.msgs[i] = m;
      else if (!back && this.older && first && bySeq(m, first) < 0) continue;
      else if (!this.newer || !last || bySeq(m, last) < 0) this.msgs.push(m);
    }
    this.msgs.sort(bySeq);
    if (this.msgs.length <= KEEP) return;
    if (back) {
      this.msgs.length = KEEP;
      this.newer = true;
    } else {
      this.msgs.splice(0, this.msgs.length - KEEP);
      this.older = true;
    }
  }

  apply(m: ConvoMsg): void {
    if (m.kind === "snapshot") {
      this.msgs = [];
      this.older = m.older ?? false;
      this.newer = false;
      this.merge(m.msgs, false);
    } else if (m.kind === "delta" || m.expanded) {
      this.merge(m.msgs, false);
    } else {
      // a page of messages before the oldest held
      this.older = m.older ?? false;
      this.merge(m.msgs, true);
    }
    if (m.cursor) this.cursor = m.cursor;
  }

  oldest(): string | null {
    return this.msgs[0]?.seq ?? null;
  }
}
