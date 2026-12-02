// drives the page in headless Chromium over the DevTools protocol, the
// way a person would: enters the pairing string, records the device
// line in the studio's device table, connects, opens the Claude pane,
// pages back to the start, and waits for the whole conversation.
//
// node drive.mjs <chrome> <page url> <pairing string> <devices.tsv> <messages wanted> <seconds> <profile dir>
//
// prints `pane` lines (id, kind, state, depth, name), `msg` lines (role,
// tool, status, first line), `csp <violations>` and `pages <clicks>`;
// exits non-zero when the page threw or the wait ran out

import { spawn } from "node:child_process";
import { appendFileSync, existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [chrome, page, pairing, devices, wantArg, secondsArg, profile] = process.argv.slice(2);
const want = Number(wantArg);
const deadline = Date.now() + Number(secondsArg) * 1000;

const flags = [`--user-data-dir=${profile}`, "--headless", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "--disable-gpu"];
if (process.getuid?.() === 0) flags.push("--no-sandbox");
const browser = spawn(chrome, [...flags, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
let browserLog = "";
browser.stderr.on("data", (d) => (browserLog = (browserLog + d).slice(-4000)));

function fail(why) {
  console.error(`drive: ${why}`);
  if (browserLog) console.error(browserLog);
  browser.kill();
  process.exit(1);
}

async function until(what, f, every = 100) {
  for (;;) {
    const v = await f();
    if (v) return v;
    if (Date.now() > deadline) fail(`timed out waiting for ${what}`);
    await sleep(every);
  }
}

const portFile = join(profile, "DevToolsActivePort");
await until("the browser", () => existsSync(portFile) && readFileSync(portFile, "utf8").includes("\n"));
const port = readFileSync(portFile, "utf8").split("\n")[0];
const targets = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const target = targets.find((t) => t.type === "page") ?? fail("no page target");

const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((ok, no) => ((ws.onopen = ok), (ws.onerror = no)));
let nextId = 0;
const pending = new Map();
const thrown = [];
ws.onmessage = (ev) => {
  const m = JSON.parse(ev.data);
  if (m.id !== undefined) {
    const p = pending.get(m.id);
    pending.delete(m.id);
    m.error ? p.no(new Error(m.error.message)) : p.ok(m.result);
  } else if (m.method === "Runtime.exceptionThrown") {
    thrown.push(m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    thrown.push(m.params.args.map((a) => a.value ?? a.description).join(" "));
  }
};
function cdp(method, params = {}) {
  const id = ++nextId;
  ws.send(JSON.stringify({ id, method, params }));
  return new Promise((ok, no) => pending.set(id, { ok, no }));
}
async function js(expression) {
  const r = await cdp("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true });
  if (r.exceptionDetails) fail(`evaluating ${expression}: ${r.exceptionDetails.text}`);
  return r.result.value;
}

await cdp("Runtime.enable");
await cdp("Page.enable");
await cdp("Page.navigate", { url: page });
await until("the page to start", () => js(`document.body?.dataset.state === "unpaired"`));

const line = await js(`document.getElementById("device-line").textContent`);
if (!/^[0-9a-f]{32}\t04[0-9a-f]{128}\tsig\tweb$/.test(line)) fail(`the device line is ${JSON.stringify(line)}`);
appendFileSync(devices, `${line}\n`);

await js(`(() => { const i = document.getElementById("pairing"); i.value = ${JSON.stringify(pairing)}; document.getElementById("pair-form").requestSubmit(); })()`);
await until("the connection", async () => {
  const s = await js(`document.body.dataset.state`);
  if (s === "disconnected" || s === "broken") fail(`the page says: ${await js(`document.getElementById("status").textContent`)}`);
  return s === "connected";
});
await until("the pane tree", () => js(`document.querySelectorAll("#tree .pane").length === 3`));
await js(`document.querySelector('#tree .pane[data-kind="agent"] > .row').click()`);

let pages = 0;
await until(
  "the whole conversation",
  async () => {
    const s = await js(`({ n: document.querySelectorAll("#msgs .msg").length, earlier: !document.getElementById("earlier").hidden, idle: document.querySelector('#tree .pane[data-id="1"]')?.dataset.state === "idle", state: document.body.dataset.state })`);
    if (s.state !== "connected") fail("the connection ended");
    if (s.earlier) {
      pages++;
      await js(`document.getElementById("earlier").click()`);
      await sleep(300);
      return false;
    }
    return s.n >= want && s.idle;
  },
  200,
);

const panes = await js(`[...document.querySelectorAll("#tree .pane")].map((p) => ["pane", p.dataset.id, p.dataset.kind, p.dataset.state, String(p.parentElement.closest(".pane") ? 1 : 0), p.querySelector(".name").textContent].join("\\t"))`);
const msgs = await js(`[...document.querySelectorAll("#msgs .msg")].map((m) => ["msg", m.dataset.role, m.dataset.tool, m.dataset.status, m.querySelector(".body").innerText.split("\\n")[0]].join("\\t"))`);
const text = await js(`document.body.innerText`);
const csp = await js(`document.body.dataset.cspViolations ?? "0"`);
for (const l of [...panes, ...msgs]) console.log(l);
console.log(`csp\t${csp}`);
console.log(`pages\t${pages}`);
const marks = ["QUEUE_MARK", "SYSPROMPT_MARK", "REMINDER_MARK", "THINK_MARK", "FILE_MARK", "EDIT_OLD_MARK", "EDIT_NEW_MARK", "WRITE_MARK", "SIDECHAIN_MARK", "HOOK_MARK", "SUMMARY_MARK"];
for (const m of marks) if (text.includes(m)) fail(`${m} is on the page`);
if (thrown.length) fail(`the page threw: ${thrown.join(" | ")}`);
ws.close();
browser.kill();
