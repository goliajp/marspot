// one conversation, read-only: messages laid out by role, tool calls as
// the one line the terminal shows, results folded under them

import { markdown } from "./md.js";
import type { Conversation, Message } from "./model.js";

export type ConvoActions = {
  earlier: () => void;
  latest: () => void;
  expand: (seq: string) => void;
};

const WHO: Record<Message["role"], string> = {
  user: "You",
  assistant: "Agent",
  tool_call: "",
  tool_result: "Result",
  notice: "",
};

function body(m: Message): HTMLElement {
  const b = document.createElement("div");
  b.className = "body";
  if (m.role === "user" || m.role === "assistant") {
    markdown(b, m.text);
  } else if (m.role === "tool_result") {
    const pre = document.createElement("pre");
    pre.textContent = m.text;
    b.append(pre);
  } else {
    b.textContent = m.text;
  }
  return b;
}

function message(m: Message, act: ConvoActions): HTMLLIElement {
  const li = document.createElement("li");
  li.className = "msg";
  li.dataset.seq = m.seq;
  li.dataset.role = m.role;
  li.dataset.tool = m.tool;
  li.dataset.status = m.status ?? "";
  const who = document.createElement("div");
  who.className = "who";
  who.textContent = [m.role === "tool_call" ? m.tool : WHO[m.role], m.status ?? ""].filter(Boolean).join(" · ");
  li.append(who, body(m));
  if (m.truncated) {
    const more = document.createElement("button");
    more.type = "button";
    more.className = "more";
    more.textContent = `Show all (${m.full_len} bytes)`;
    more.addEventListener("click", () => act.expand(m.seq));
    li.append(more);
  }
  return li;
}

export function renderConvo(list: HTMLOListElement, earlier: HTMLButtonElement, latest: HTMLButtonElement, c: Conversation, act: ConvoActions): void {
  const stick = !c.newer && list.scrollHeight - list.scrollTop - list.clientHeight < 8;
  earlier.hidden = !c.older;
  earlier.onclick = () => act.earlier();
  latest.hidden = !c.newer;
  latest.onclick = () => act.latest();
  list.replaceChildren(...c.msgs.map((m) => message(m, act)));
  if (stick) list.scrollTop = list.scrollHeight;
}
