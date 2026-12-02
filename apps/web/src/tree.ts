// the pane tree: windows, their panes in order, shadow panes under the
// pane that opened them, each with its agent and state

import type { Pane } from "./model.js";

const STATES: Record<string, string> = {
  busy: "busy",
  awaiting_approval: "waiting for approval",
  asked: "asked a question",
  idle: "idle",
  dormant: "asleep",
  needs_desk: "needs the desk",
  other: "",
};

function label(p: Pane): string {
  const s = STATES[p.state] ?? "";
  return p.state === "needs_desk" && p.reason ? `${s} (${p.reason.replace("_", " ")})` : s;
}

function item(p: Pane, all: Pane[], selected: string | null, pick: (p: Pane) => void): HTMLLIElement {
  const li = document.createElement("li");
  li.className = "pane";
  li.dataset.id = String(p.id);
  li.dataset.kind = p.kind;
  li.dataset.state = p.state;
  const row = document.createElement("button");
  row.type = "button";
  row.className = "row";
  row.disabled = !p.session;
  if (p.session && p.session === selected) row.setAttribute("aria-current", "true");
  const name = document.createElement("span");
  name.className = "name";
  name.textContent = p.name || p.title || `pane ${p.id}`;
  const meta = document.createElement("span");
  meta.className = "meta";
  meta.textContent = [p.kind === "shadow" ? "shadow" : "", p.agent || (p.kind === "shell" ? "shell" : ""), p.title].filter(Boolean).join(" · ");
  const state = document.createElement("span");
  state.className = "state";
  state.textContent = label(p);
  row.append(name, meta, state);
  row.addEventListener("click", () => pick(p));
  li.append(row);
  const children = all.filter((c) => c.parent === p.id);
  if (children.length) li.append(list(children, all, selected, pick));
  return li;
}

function list(panes: Pane[], all: Pane[], selected: string | null, pick: (p: Pane) => void): HTMLUListElement {
  const ul = document.createElement("ul");
  for (const p of [...panes].sort((a, b) => a.order - b.order)) ul.append(item(p, all, selected, pick));
  return ul;
}

export function renderTree(out: HTMLElement, panes: Pane[], selected: string | null, pick: (p: Pane) => void): void {
  const ids = new Set(panes.map((p) => p.id));
  const roots = panes.filter((p) => p.parent === null || !ids.has(p.parent));
  const windows = [...new Set(roots.map((p) => p.window))].sort((a, b) => a - b);
  const nodes = windows.map((w) => {
    const sec = document.createElement("section");
    sec.className = "window";
    const h = document.createElement("h2");
    h.textContent = `Window ${w}`;
    sec.append(h, list(roots.filter((p) => p.window === w), panes, selected, pick));
    return sec;
  });
  out.replaceChildren(...nodes);
}
