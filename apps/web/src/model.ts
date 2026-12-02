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

export class Conversation {
  msgs: Message[] = [];
  older = false;
  cursor: Cursor | null = null;

  constructor(readonly session: string) {}

  private merge(incoming: Message[]): void {
    const at = new Map(this.msgs.map((m, i) => [m.seq, i]));
    for (const m of incoming) {
      const i = at.get(m.seq);
      if (i === undefined) this.msgs.push(m);
      else this.msgs[i] = m;
    }
    this.msgs.sort(bySeq);
    if (this.msgs.length > KEEP) {
      this.msgs.splice(0, this.msgs.length - KEEP);
      this.older = true;
    }
  }

  apply(m: ConvoMsg): void {
    if (m.kind === "snapshot") {
      this.msgs = [];
      this.older = m.older ?? false;
      this.merge(m.msgs);
    } else if (m.kind === "delta") {
      this.merge(m.msgs);
    } else if (m.expanded) {
      this.merge(m.msgs);
    } else {
      // a page of messages before the oldest held
      this.older = m.older ?? false;
      this.merge(m.msgs);
    }
    if (m.cursor) this.cursor = m.cursor;
  }

  oldest(): string | null {
    return this.msgs[0]?.seq ?? null;
  }
}
