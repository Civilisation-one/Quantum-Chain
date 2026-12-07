// Drives the DEX in headless Chrome or Edge over the DevTools protocol, against a dev chain
// (web/dev-chain.sh): import a key file, swap, add and remove liquidity, send, lock and unlock,
// browse the country registry. Fails on any page error or Content-Security-Policy violation.
//
//   node web/test/ui-e2e.mjs <dex url> <rpc url> <user key file> [browser executable]

import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const [dexUrl, rpc, keyPath, browser = "C:/Program Files/Google/Chrome/Application/chrome.exe"] = process.argv.slice(2);
const profile = mkdtempSync(join(tmpdir(), "civ1-ui-"));
const port = 9333;
// CIV1_BROWSER_ARGS: extra browser arguments, e.g. `--no-sandbox` where the sandbox can't start
// (containers, CI runners, running as root).
const extra = (process.env.CIV1_BROWSER_ARGS ?? "").split(" ").filter(Boolean);
const proc = spawn(browser, [...extra, `--remote-debugging-port=${port}`, "--headless=new", `--user-data-dir=${profile}`, "--no-first-run", "about:blank"], { stdio: "ignore" });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let ws;
let id = 0;
const pending = new Map();
const problems = [];
async function connect() {
  for (let i = 0; i < 50; i++) {
    try {
      const targets = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const page = targets.find((t) => t.type === "page");
      if (page) {
        ws = new WebSocket(page.webSocketDebuggerUrl);
        await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
        ws.onmessage = (m) => {
          const msg = JSON.parse(m.data);
          if (msg.id && pending.has(msg.id)) {
            pending.get(msg.id)(msg);
            pending.delete(msg.id);
          } else if (msg.method === "Runtime.exceptionThrown") problems.push(`exception: ${msg.params.exceptionDetails.exception?.description ?? msg.params.exceptionDetails.text}`);
          else if (msg.method === "Log.entryAdded" && msg.params.entry.level === "error") problems.push(`log: ${msg.params.entry.text}`);
          else if (msg.method === "Runtime.consoleAPICalled" && msg.params.type === "error") problems.push(`console: ${msg.params.args.map((a) => a.value ?? a.description).join(" ")}`);
        };
        return;
      }
    } catch {
      /* not up yet */
    }
    await sleep(200);
  }
  throw new Error("browser didn't start");
}
const send = (method, params = {}) =>
  new Promise((r, j) => {
    const n = ++id;
    pending.set(n, (msg) => (msg.error ? j(new Error(`${method}: ${msg.error.message}`)) : r(msg.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
const evaluate = async (expression) => {
  const r = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(`${expression}: ${r.exceptionDetails.exception?.description}`);
  return r.result.value;
};
const text = (sel) => evaluate(`document.querySelector(${JSON.stringify(sel)})?.textContent ?? ""`);
const until = async (what, fn, secs = 60) => {
  for (let i = 0; i < secs * 4; i++) {
    if (await fn()) return;
    await sleep(250);
  }
  throw new Error(`timed out: ${what} (notice: ${await text("#notice")})`);
};
const check = (cond, what) => {
  if (!cond) throw new Error(`FAILED: ${what}`);
  console.log(`ok - ${what}`);
};
// Set a form field and fire `input`, as typing would.
const fill = (form, name, value) =>
  evaluate(`(() => { const e = document.getElementById(${JSON.stringify(form)}).elements[${JSON.stringify(name)}]; e.value = ${JSON.stringify(value)}; e.dispatchEvent(new Event("input", { bubbles: true })); })()`);
const submitForm = (form) => evaluate(`document.getElementById(${JSON.stringify(form)}).requestSubmit()`);
const tab = (name) => evaluate(`document.querySelector('#tabs button[data-tab=${name}]').click()`);
const balance = async (token) => {
  const rows = await evaluate(`[...document.querySelectorAll("#balances tr")].map((r) => [...r.cells].map((c) => c.textContent))`);
  const row = rows.find((r) => r[0] === token);
  return row ? Number(row[1].replace(/,/g, "").split(" ")[0]) : 0;
};
const noticeHas = (re) => async () => re.test(await text("#notice"));

try {
  await connect();
  await send("Runtime.enable");
  await send("Log.enable");
  await send("Page.enable");
  await send("Page.navigate", { url: `${dexUrl}/?rpc=${encodeURIComponent(rpc)}` });
  await until("page connected to the chain", async () => /protocol 5/.test(await text("#net")));
  check(true, "the page loads its WebAssembly under its CSP and reads the chain");

  // Import the dev chain's plaintext user key, stored encrypted under a new password.
  const doc = await send("DOM.getDocument");
  const { nodeId } = await send("DOM.querySelector", { nodeId: doc.root.nodeId, selector: "#import-form input[type=file]" });
  await send("DOM.setFileInputFiles", { nodeId, files: [resolve(keyPath)] });
  await fill("import-form", "newpw", "a long local password");
  await submitForm("import-form");
  await until("wallet open", async () => !(await evaluate(`document.getElementById("wallet-open").hidden`)));
  await until("balances shown", async () => (await balance("USDC")) > 0);
  const stored = await evaluate(`localStorage.getItem("civ1.keyfile")`);
  check(stored.includes("encrypted_seed") && !stored.includes('"seed"'), "the imported plaintext key is stored only encrypted");
  const usdc0 = await balance("USDC");
  const civ10 = await balance("CIV1");
  check(usdc0 >= 100000, `the user holds the dev chain's test USDC (${usdc0})`);

  // Swap 100 CIV1 for USDC through the router.
  await tab("swap");
  await fill("swap-form", "input", "civ1");
  await fill("swap-form", "amount", "100");
  await until("quote", async () => /≈/.test(await text("#quote")));
  const q = await text("#quote");
  check(/USDC \(at least/.test(q) && /1 leg/.test(q), `a router quote: ${q}`);
  await submitForm("swap-form");
  await until("swap done", noticeHas(/Swap done/));
  await tab("wallet");
  await until("USDC up", async () => (await balance("USDC")) > usdc0);
  const got = (await balance("USDC")) - usdc0;
  check(got > 9.9 && got < 10, `100 CIV1 bought ${got} USDC at 0.1 USDC/CIV1 less the 0.30% fee and impact`);

  // Pools: listed, active, with a price; add then remove liquidity.
  await tab("pools");
  await until("pool row", async () => /CIV1\/USDC/.test(await text("#pool-list")));
  check(/ACTIVE/.test(await text("#pool-list")), "the pool shows as ACTIVE");
  await fill("add-form", "civ1", "10");
  await until("other side", async () => /USDC at the pool's ratio/.test(await text("#add-other")));
  await submitForm("add-form");
  await until("liquidity added", noticeHas(/Liquidity added/));
  await tab("wallet");
  await until("LP shown", async () => /LP CIV1\/USDC/.test(await text("#balances")));
  check(true, "the LP position appears in the wallet");
  await tab("pools");
  await fill("remove-form", "percent", "100");
  await until("removal quote", async () => /shares: about/.test(await text("#remove-out")));
  await submitForm("remove-form");
  await until("liquidity removed", noticeHas(/Liquidity removed/));
  check(true, "liquidity added and fully removed");

  // Send CIV1 to the faucet's address... any valid address will do.
  await tab("wallet");
  const before = await balance("CIV1");
  await fill("send-form", "token", "civ1");
  await fill("send-form", "to", "ab".repeat(32));
  await fill("send-form", "amount", "1.5");
  await submitForm("send-form");
  await until("sent", noticeHas(/Sent 1\.5 CIV1/));
  await until("CIV1 down", async () => (await balance("CIV1")) < before - 1.5);
  check(true, "a CIV1 transfer from the page");

  // Lock, then unlock with the password.
  await evaluate(`document.getElementById("lock").click()`);
  check(!(await evaluate(`document.getElementById("wallet-locked").hidden`)), "locking forgets the seed and asks for the password");
  await fill("unlock-form", "pw", "a long local password");
  await submitForm("unlock-form");
  await until("unlocked", async () => !(await evaluate(`document.getElementById("wallet-open").hidden`)));
  check(true, "unlocks with the password");

  // Countries.
  await tab("countries");
  await until("registry", async () => (await evaluate(`document.querySelectorAll("#country-list tbody tr").length`)) === 137);
  await evaluate(`(() => { const e = document.getElementById("country-search"); e.value = "japan"; e.dispatchEvent(new Event("input")); })()`);
  check((await text("#country-list tbody")).includes("Japan (JP)"), "137 countries, searchable");

  await tab("bridge");
  await until("bridge info", async () => /deposit\(amount, civ1Recipient\)/.test(await text("#deposit-info")));
  check(true, "deposit instructions name the vault and the recipient");

  check(civ10 > 0, "started funded");
  check(problems.length === 0, `no page errors or CSP violations${problems.length ? ": " + problems.join("; ") : ""}`);
  console.log("all passed");
} catch (e) {
  console.error(String(e.message ?? e));
  if (problems.length) console.error("page problems:", problems);
  process.exitCode = 1;
} finally {
  ws?.close();
  proc.kill();
  await sleep(500);
  try {
    rmSync(profile, { recursive: true, force: true });
  } catch {
    /* the browser may still hold files */
  }
}
