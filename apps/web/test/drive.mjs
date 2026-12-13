// drives the page in headless Chromium over the DevTools protocol, the
// way a person would: enters the pairing string, pairs through the relay,
// opens the Claude pane, pages back to the start, and waits for the whole
// conversation.
//
// node drive.mjs <chrome> <page url> <pairing string> <messages wanted> <seconds> <profile dir>
//
// CHROME_ARGS: a JSON array of more browser flags (a test relay's
// certificate).  PANES: the panes the tree must show (default 3; empty for
// any number with an agent pane among them); IDLE_PANE:
// a pane whose state must be idle before the wait ends (default 1; empty
// for none).
//
// With RESTART_PID (the remote process), RESTART_CMD (a JSON argv that
// starts it again), RESTART_READY (a file the new one writes `registered`
// to once the relay has it) and RESTART_PIDFILE (where the new one's pid
// goes, for the caller to end it whatever happens here), it then stops the
// remote process, waits for the page to offer the pairing form again,
// starts a new one and connects again, as the paired device, without
// reloading and with the pairing field left empty.
//
// prints `pane` lines (id, kind, state, depth, name), `msg` lines (role,
// tool, status, first line), `csp <violations>`, `pinned <0|1>` (the page
// may connect to the relay's origin only), `pages <clicks>`, `stored <0|1>`
// (the page kept the studio's record and not the pairing key) and
// `reconnected <0|1>`; exits non-zero when the page threw or the wait ran out

import { execFileSync, spawn } from "node:child_process";
import { existsSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const [chrome, page, pairing, wantArg, secondsArg, profile] = process.argv.slice(2);
const want = Number(wantArg);
const deadline = Date.now() + Number(secondsArg) * 1000;
const panesWanted = process.env.PANES ?? "3";
const idlePane = process.env.IDLE_PANE ?? "1";

const flags = [`--user-data-dir=${profile}`, "--headless", "--remote-debugging-port=0", "--no-first-run", "--no-default-browser-check", "--disable-gpu", ...JSON.parse(process.env.CHROME_ARGS ?? "[]")];
// on macOS the browser would otherwise ask the login keychain for a key
if (process.platform === "darwin") flags.push("--use-mock-keychain", "--password-store=basic");
if (process.getuid?.() === 0) flags.push("--no-sandbox");
const browser = spawn(chrome, [...flags, "about:blank"], { stdio: ["ignore", "ignore", "pipe"] });
let browserLog = "";
browser.stderr.on("data", (d) => (browserLog = (browserLog + d).slice(-4000)));

// the remote process this started: it ends with this script, however it ends
let restarted = null;
process.on("exit", () => {
  browser.kill();
  restarted?.kill();
});
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(sig, () => process.exit(1));
process.on("uncaughtException", (e) => fail(`uncaught: ${e?.stack ?? e}`));
process.on("unhandledRejection", (e) => fail(`unhandled: ${e?.stack ?? e}`));

function fail(why) {
  console.error(`drive: ${why}`);
  if (browserLog) console.error(browserLog);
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

// `text` in the pairing field; empty reaches the studio the page has kept
// the state is marked first, so a connection from before is not taken for
// this one
async function submitPage(text) {
  await js(`(() => { const i = document.getElementById("pairing"); i.value = ${JSON.stringify(text)}; document.body.dataset.state = "submitted"; document.getElementById("pair-form").requestSubmit(); })()`);
}

async function connectPage(text) {
  await submitPage(text);
  await until("the connection", async () => {
    const s = await js(`document.body.dataset.state`);
    if (s === "disconnected" || s === "broken" || s === "unpaired") fail(`the page says: ${await js(`document.getElementById("status").textContent`)}`);
    return s === "connected";
  });
  const tree = panesWanted === "" ? `document.querySelector('#tree .pane[data-kind="agent"]') !== null` : `document.querySelectorAll("#tree .pane").length === ${Number(panesWanted)}`;
  await until("the pane tree", () => js(tree));
}

await connectPage(pairing);

// what the page keeps once paired: the studio's record, never the pairing
// string or its pairing key (bytes 49 to 81 of the decoded string)
const pairKey = Buffer.from(pairing.trim().slice(4), "base64url").subarray(49, 81).toString("hex");
const kept = await js(`JSON.stringify(Object.fromEntries(Object.entries(localStorage)))`);
const stored = kept.includes('"marspot.studio"') && !kept.includes(pairKey) && !kept.includes(pairing.trim().slice(4, 40)) ? 1 : 0;

await js(`document.querySelector('#tree .pane[data-kind="agent"] > .row').click()`);

let pages = 0;
await until(
  "the whole conversation",
  async () => {
    const s = await js(`({ n: document.querySelectorAll("#msgs .msg").length, earlier: !document.getElementById("earlier").hidden, idle: ${JSON.stringify(idlePane)} === "" || document.querySelector('#tree .pane[data-id=${JSON.stringify(idlePane)}]')?.dataset.state === "idle", state: document.body.dataset.state })`);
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
// connected to the relay, the page may reach no other origin
const pinned = await js(`(async () => {
  const seen = [];
  const on = (e) => seen.push(e.effectiveDirective + " " + e.blockedURI);
  document.addEventListener("securitypolicyviolation", on);
  try { await fetch("https://127.0.0.2:9/"); } catch {}
  await new Promise((r) => setTimeout(r, 300));
  document.removeEventListener("securitypolicyviolation", on);
  return seen.some((s) => s.startsWith("connect-src https://127.0.0.2:9")) ? 1 : 0;
})()`);
for (const l of [...panes, ...msgs]) console.log(l);
console.log(`csp\t${csp}`);
console.log(`pinned\t${pinned}`);
console.log(`pages\t${pages}`);
console.log(`stored\t${stored}`);
const marks = ["QUEUE_MARK", "SYSPROMPT_MARK", "REMINDER_MARK", "THINK_MARK", "FILE_MARK", "EDIT_OLD_MARK", "EDIT_NEW_MARK", "WRITE_MARK", "SIDECHAIN_MARK", "HOOK_MARK", "SUMMARY_MARK"];
for (const m of marks) if (text.includes(m)) fail(`${m} is on the page`);
if (thrown.length) fail(`the page threw: ${thrown.join(" | ")}`);

let reconnected = 0;
if (process.env.RESTART_PID) {
  const selectedPane = await js(`document.querySelector('#tree .row[aria-current="true"]').parentElement.dataset.id`);
  const lastSeq = await js(`document.querySelector("#msgs .msg:last-child").dataset.seq`);
  const [cmd, ...args] = JSON.parse(process.env.RESTART_CMD);
  const ready = process.env.RESTART_READY;
  process.kill(Number(process.env.RESTART_PID));
  await until("the page to offer the pairing form again", () =>
    js(`document.body.dataset.state === "disconnected" && !document.getElementById("pair").hidden && document.getElementById("main").hidden && document.querySelectorAll("#tree .pane, #msgs .msg").length === 0`),
  );
  rmSync(ready, { force: true });
  const log = openSync(process.env.RESTART_LOG ?? "/dev/null", "a");
  restarted = spawn(cmd, args, { stdio: ["ignore", log, log] });
  writeFileSync(process.env.RESTART_PIDFILE, `${restarted.pid}\n`);
  await until("the new remote process to register with the relay", () => existsSync(ready) && readFileSync(ready, "utf8").startsWith("registered"));
  await connectPage("");
  await until("the previously selected pane and its latest conversation", () =>
    js(`document.querySelector('#tree .row[aria-current="true"]')?.parentElement.dataset.id === ${JSON.stringify(selectedPane)} &&
        document.querySelector("#msgs .msg:last-child")?.dataset.seq === ${JSON.stringify(lastSeq)}`),
  );
  if (thrown.length) fail(`the page threw: ${thrown.join(" | ")}`);
  reconnected = 1;
}
console.log(`reconnected\t${reconnected}`);

// With REPAIR_DIR (the remote process's directory) and PAIR_CMD (a JSON
// argv that prints a fresh pairing string): the studio forgets this device
// while the page still keeps its record, and a pasted string pairs it
// again; then the page loses its record while the studio keeps the device
// (a pairing cut off before the page saw it let in), and a pasted string
// pairs it again with the same line; then the studio knows the device's id
// by another key and refuses a pairing, saying so, with the kept record
// offered and kept, the same string then refused as used, and without a
// record keeping none; then, forgotten
// once more, a fresh string pairs it.  Prints `repaired <0|1>`
let repaired = 0;
if (process.env.REPAIR_DIR) {
  const [cmd, ...args] = JSON.parse(process.env.PAIR_CMD);
  const table = join(process.env.REPAIR_DIR, "devices.tsv");
  const fresh = () => execFileSync(cmd, args, { encoding: "utf8" }).trim();
  const paired = () => readFileSync(table, "utf8").split("\n").filter((l) => l.endsWith("\tpaired")).length;
  const keeps = () => js(`localStorage.getItem("marspot.studio") !== null`);
  const said = () => js(`document.getElementById("status").textContent`);
  const refused = async (what) => {
    await until(what, async () => {
      const s = await js(`document.body.dataset.state`);
      if (s === "connected") fail(`the studio let in a pairing it should refuse: ${what}`);
      return s === "disconnected";
    });
    if (!(await js(`!document.getElementById("pair").hidden`))) fail("the pairing form is not offered after a refused pairing");
    const text = await said();
    // the page names the machine as a person knows it, never by its role
    if (/studio/i.test(text)) fail(`a refusal names the studio: ${text}`);
    return text;
  };

  writeFileSync(table, "");
  if (!(await keeps())) fail("the page kept no record before the studio forgot it");
  await connectPage(fresh());
  if (paired() !== 1) fail("a pasted string did not pair the device the studio forgot");

  const line = readFileSync(table, "utf8");
  await js(`localStorage.clear()`);
  await connectPage(fresh());
  if (readFileSync(table, "utf8") !== line) fail("pairing again with the recorded key changed the studio's line");
  if (!(await keeps())) fail("the page kept no record after pairing again");

  const id = line.split("\t")[0];
  writeFileSync(table, `${id}\t04${"ab".repeat(64)}\tsig\tother\n`);
  // the studio's own reason, carried by the relay, not the text for a studio that only closed
  const reason = "knows this device by another key: remove this device on your Mac";
  const spent = fresh();
  await submitPage(spent);
  let text = await refused("the studio to refuse a pairing under another key");
  if (!text.includes(reason) || !text.includes("Leave the field empty")) fail(`a refusal with a kept record says: ${text}`);
  if (!(await keeps())) fail("a refused pairing dropped the record kept from before");
  // the refusal spent the string: the studio says the pairing is closed
  await submitPage(spent);
  text = await refused("the studio to refuse the spent string");
  if (!text.includes("was used already")) fail(`the spent string's refusal says: ${text}`);

  await js(`localStorage.clear()`);
  await submitPage(fresh());
  text = await refused("the studio to refuse a pairing without a record");
  if (!text.includes(reason) || text.includes("Leave the field empty")) fail(`a refusal without a record says: ${text}`);
  if (await keeps()) fail("the page kept the studio after the studio refused the pairing");

  writeFileSync(table, "");
  await connectPage(fresh());
  if (paired() !== 1) fail("a fresh string after a refused pairing did not pair the device");
  if (!(await keeps())) fail("the page kept no record after pairing again");
  if (thrown.length) fail(`the page threw: ${thrown.join(" | ")}`);
  repaired = 1;
}
console.log(`repaired\t${repaired}`);
ws.close();
process.exit(0);
