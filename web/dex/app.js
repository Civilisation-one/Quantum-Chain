// CIV1 DEX: a wallet and exchange in the browser. Keys are made, encrypted and used here, with
// the same WebAssembly code the CLI's key files and signatures come from (crates/civ1-wallet).
// Data from the chain is only ever inserted as text.

import init, * as wallet from "./pkg/civ1_wallet.js";
import { parseJson, stringifyJson } from "./json.js";

const cfg = window.CIV1_CONFIG ?? {};
const RPC = (new URLSearchParams(location.search).get("rpc") ?? cfg.rpc ?? location.origin).replace(/\/$/, "");
const KEY_STORE = "civ1.keyfile";
const CIV1_DECIMALS = 9;
const LOCK_AFTER_MS = 15 * 60 * 1000;

const $ = (id) => document.getElementById(id);
const el = (tag, props = {}, ...children) => {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "class") e.className = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v);
  }
  for (const c of children) e.append(c instanceof Node ? c : String(c));
  return e;
};

// ---------- amounts: exact BigInt base units ----------

function fmt(units, decimals, maxFraction = 6) {
  const u = BigInt(units);
  const neg = u < 0n;
  const abs = neg ? -u : u;
  const base = 10n ** BigInt(decimals);
  let frac = (abs % base).toString().padStart(decimals, "0").slice(0, maxFraction).replace(/0+$/, "");
  const whole = (abs / base).toString().replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return `${neg ? "-" : ""}${whole}${frac ? "." + frac : ""}`;
}

function parseAmount(text, decimals) {
  const t = String(text).trim().replace(/,/g, "");
  if (!/^\d*(\.\d*)?$/.test(t) || t === "" || t === ".") throw new Error("enter a number");
  const [w, f = ""] = t.split(".");
  if (f.length > decimals) throw new Error(`at most ${decimals} decimal places`);
  const units = BigInt(w || "0") * 10n ** BigInt(decimals) + BigInt((f + "0".repeat(decimals)).slice(0, decimals) || "0");
  if (units <= 0n) throw new Error("the amount must be above zero");
  if (units > 18446744073709551615n) throw new Error("amount too large");
  return units;
}

const lessBps = (x, bps) => (BigInt(x) * (10000n - BigInt(bps))) / 10000n;

// ---------- RPC ----------

async function get(path) {
  const r = await fetch(`${RPC}/${path}`);
  const v = parseJson(await r.text());
  if (!r.ok) throw new Error(v?.error ?? `${path}: HTTP ${r.status}`);
  return v;
}

async function getOr(path, fallback) {
  try {
    return await get(path);
  } catch {
    return fallback;
  }
}

const S = {
  genesis: null,
  status: null,
  assets: [], // {id, symbol, decimals, paused}
  pools: [], // {asset, pool, factory?}
  frx: false,
  seed: null,
  address: null,
  pendingNonce: null,
  lockTimer: null,
};

const tokenInfo = (id) => (id === "civ1" ? { symbol: "CIV1", decimals: CIV1_DECIMALS } : S.assets.find((a) => a.id === id) ?? { symbol: id.slice(0, 8), decimals: 0 });
const symbol = (id) => tokenInfo(id).symbol;

function notice(text, kind = "info") {
  const n = $("notice");
  n.textContent = text;
  n.className = `notice ${kind}`;
  n.hidden = !text;
  if (kind !== "error" && text) window.scrollTo({ top: 0, behavior: "smooth" });
}

async function refreshChain() {
  [S.genesis, S.status] = await Promise.all([S.genesis ?? get("genesis"), get("status")]);
  S.assets = (await getOr("assets", [])).map((a) => ({ id: a.id, symbol: a.symbol, decimals: a.decimals, paused: a.paused }));
  S.frx = S.status.protocol_version >= 5;
  if (S.frx) {
    S.pools = (await getOr("frx/pools", [])).filter((p) => p.pool).map((p) => ({ asset: p.factory.asset, pool: p.pool, factory: p.factory }));
  } else if (S.status.protocol_version >= 4) {
    S.pools = (await getOr("pools", [])).map((p) => ({ asset: p.asset, pool: p }));
  } else {
    S.pools = [];
  }
  const s = S.status;
  const up = s.scheduled_upgrade ? ` · v${s.scheduled_upgrade.version} at ${s.scheduled_upgrade.activation_height}` : "";
  $("net").textContent = `${s.chain_id} · height ${s.height} · protocol ${s.protocol_version}${up}`;
}

// ---------- transactions ----------

async function submit(payload) {
  if (!S.seed) throw new Error("unlock the wallet first");
  const acct = await get(`account/${S.address}`);
  const nonce = Math.max(acct.nonce, S.pendingNonce ?? 0);
  const request = stringifyJson({
    chain_id: S.genesis.chain_id,
    nonce,
    min_fee: S.genesis.params.min_fee,
    protocol_version: Math.max(S.status.protocol_version, S.status.scheduled_upgrade?.version ?? 0),
    payload,
  });
  const tx = wallet.sign_tx(S.seed, request);
  const r = await fetch(`${RPC}/tx`, { method: "POST", headers: { "content-type": "application/json" }, body: tx });
  const v = parseJson(await r.text());
  if (!r.ok) throw new Error(v.error ?? `HTTP ${r.status}`);
  S.pendingNonce = nonce + 1;
  notice(`Submitted ${String(v.hash).slice(0, 16)}… waiting for the block.`);
  for (let i = 0; i < 60; i++) {
    await new Promise((res) => setTimeout(res, 1000));
    if ((await get(`account/${S.address}`)).nonce > nonce) {
      S.pendingNonce = null;
      return v.hash;
    }
  }
  throw new Error("not included within a minute; it may still be pending");
}

// Run a form action with its button disabled and errors shown.
function action(form, fn) {
  form.addEventListener("submit", async (e) => {
    e.preventDefault();
    const btn = form.querySelector("button[type=submit]");
    btn.disabled = true;
    try {
      await fn(new FormData(form));
    } catch (err) {
      notice(String(err.message ?? err), "error");
    } finally {
      btn.disabled = false;
      touch();
    }
  });
}

// ---------- wallet ----------

function storedKeyfile() {
  try {
    return localStorage.getItem(KEY_STORE);
  } catch {
    return null;
  }
}

function touch() {
  clearTimeout(S.lockTimer);
  if (S.seed) S.lockTimer = setTimeout(lock, LOCK_AFTER_MS);
}

function lock() {
  S.seed = null;
  showWallet();
}

// Argon2id takes a moment: let the page repaint first.
const slow = (fn) => new Promise((res, rej) => setTimeout(() => {
  try {
    res(fn());
  } catch (e) {
    rej(e);
  }
}, 30));

// A key file names its key's address, and an address is a hash under a domain that changed when
// the network was restarted under the name CIV1. A wallet stored here by an earlier version of
// this page names an address its key no longer has. The key is the same: correct the stored file
// once, and say so, because anything sent to the old address is lost.
function upgradeStoredKeyfile() {
  const kf = storedKeyfile();
  if (!kf) return;
  const current = wallet.upgrade_keyfile(kf);
  if (current === kf) return;
  localStorage.setItem(KEY_STORE, current);
  notice(`This wallet's address changed when the network was restarted. It is now ${wallet.keyfile_address(current)}. Send nothing to the old one, and export the key file again.`);
}

function showWallet() {
  const kf = storedKeyfile();
  $("wallet-none").hidden = !!kf;
  $("wallet-locked").hidden = !kf || !!S.seed;
  $("wallet-open").hidden = !S.seed;
  if (kf) {
    // Derived from the public key by the wallet code, never read from the file's own field.
    S.address = wallet.keyfile_address(kf);
    $("locked-address").textContent = S.address;
  }
  if (S.seed) {
    $("address").textContent = S.address;
    refreshBalances();
  }
}

async function refreshBalances() {
  if (!S.address) return;
  const tbody = $("balances");
  const acct = await getOr(`account/${S.address}`, { balance: 0 });
  const rows = [el("tr", {}, el("td", {}, "CIV1"), el("td", { class: "num" }, fmt(acct.balance, CIV1_DECIMALS)))];
  for (const a of S.assets) {
    const b = await getOr(`asset/${a.id}/balance/${S.address}`, { amount: 0 });
    rows.push(el("tr", {}, el("td", {}, a.symbol), el("td", { class: "num" }, fmt(b.amount, a.decimals))));
  }
  for (const p of S.pools) {
    const lp = await getOr(`pool/${p.asset}/position/${S.address}`, { shares: 0 });
    if (BigInt(lp.shares) > 0n) rows.push(el("tr", {}, el("td", {}, `LP CIV1/${symbol(p.asset)}`), el("td", { class: "num" }, `${lp.shares} shares`)));
  }
  tbody.replaceChildren(...rows);
}

function download(name, text) {
  const a = el("a", { href: URL.createObjectURL(new Blob([text], { type: "application/json" })), download: name });
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 1000);
}

function setupWallet() {
  action($("create-form"), async (f) => {
    if (f.get("pw") !== f.get("pw2")) throw new Error("the passwords differ");
    notice("Creating your key (a few seconds)…");
    const seed = wallet.generate_seed();
    const kf = await slow(() => wallet.encrypt_key(seed, f.get("pw")));
    localStorage.setItem(KEY_STORE, kf);
    S.seed = seed;
    download(`civ1-${wallet.keyfile_address(kf).slice(0, 8)}.json`, kf);
    notice("Wallet created. Its encrypted key file was downloaded: keep it safe, with your password.");
    showWallet();
  });
  action($("import-form"), async (f) => {
    const file = await f.get("file").text();
    const text = wallet.upgrade_keyfile(file);
    notice("Unlocking…");
    const seed = await slow(() => wallet.unlock_key(text, f.get("pw") ?? ""));
    let kf = text;
    if (!JSON.parse(text).encrypted_seed) {
      if ((f.get("newpw") ?? "").length < 12) throw new Error("a plaintext key file needs a new password (12+ characters) to be stored here");
      kf = await slow(() => wallet.encrypt_key(seed, f.get("newpw")));
    }
    localStorage.setItem(KEY_STORE, kf);
    S.seed = seed;
    notice(text === file ? "Wallet imported." : "Wallet imported. Its key file named an address from before the network was restarted: the address shown here is the current one. Send nothing to the old one, and export the key file again.");
    showWallet();
  });
  action($("unlock-form"), async (f) => {
    notice("Unlocking…");
    S.seed = await slow(() => wallet.unlock_key(storedKeyfile(), f.get("pw")));
    notice("");
    $("unlock-form").reset();
    showWallet();
  });
  $("lock").onclick = lock;
  $("refresh").onclick = () => refreshAll();
  $("export").onclick = () => download(`civ1-${S.address.slice(0, 8)}.json`, storedKeyfile());
  $("copy-address").onclick = () => navigator.clipboard?.writeText(S.address);
  $("forget-locked").onclick = () => {
    if (confirm("Remove the wallet from this browser? Without your key file backup, its funds are lost.")) {
      localStorage.removeItem(KEY_STORE);
      S.address = null;
      showWallet();
    }
  };
  if (cfg.faucet) {
    $("faucet-link").href = cfg.faucet;
    $("faucet-link").hidden = false;
  }
  action($("send-form"), async (f) => {
    const token = f.get("token");
    const to = f.get("to").trim().toLowerCase();
    const amount = parseAmount(f.get("amount"), tokenInfo(token).decimals);
    const payload = token === "civ1" ? { type: "transfer", to, amount } : { type: "transfer_asset", asset: token, to, amount };
    await submit(payload);
    notice(`Sent ${fmt(amount, tokenInfo(token).decimals)} ${symbol(token)}.`, "ok");
    $("send-form").reset();
    refreshBalances();
  });
}

// ---------- swap ----------

let quoteSeq = 0;

function swapRoute(input, output, amount) {
  // Protocol 5: the FRX router. Protocol 4: a single pool, CIV1 on one side.
  if (S.frx) return { path: `frx/quote?input=${input}&output=${output}&amount_in=${amount}` };
  if (input === "civ1" && output !== "civ1") return { path: `pool/${output}/quote?direction=civ1_for_asset&amount_in=${amount}`, asset: output, direction: "civ1_for_asset" };
  if (output === "civ1" && input !== "civ1") return { path: `pool/${input}/quote?direction=asset_for_civ1&amount_in=${amount}`, asset: input, direction: "asset_for_civ1" };
  return null;
}

async function quote() {
  const f = new FormData($("swap-form"));
  const box = $("quote");
  const seq = ++quoteSeq;
  try {
    const [input, output] = [f.get("input"), f.get("output")];
    if (input === output) throw new Error("choose two different tokens");
    const amount = parseAmount(f.get("amount"), tokenInfo(input).decimals);
    const route = swapRoute(input, output, amount);
    if (!route) throw new Error("asset-to-asset routes need protocol 5");
    const q = await get(route.path);
    if (seq !== quoteSeq) return null;
    const slipBps = Math.round(parseFloat(f.get("slippage") || "0.5") * 100);
    if (!(slipBps >= 0 && slipBps <= 5000)) throw new Error("slippage must be between 0 and 50%");
    const minOut = lessBps(q.amount_out, slipBps);
    const legs = q.legs ? ` · ${q.legs.length} leg${q.legs.length > 1 ? "s" : ""}, ${q.blocks} block${q.blocks > 1 ? "s" : ""}` : "";
    box.textContent = `≈ ${fmt(q.amount_out, tokenInfo(output).decimals)} ${symbol(output)} (at least ${fmt(minOut, tokenInfo(output).decimals)})${legs}`;
    box.className = "quote";
    return { input, output, amount, minOut, route };
  } catch (e) {
    if (seq === quoteSeq) {
      box.textContent = String(e.message ?? e);
      box.className = "quote muted";
    }
    return null;
  }
}

function setupSwap() {
  const form = $("swap-form");
  let t;
  form.addEventListener("input", () => {
    clearTimeout(t);
    t = setTimeout(quote, 300);
  });
  action(form, async () => {
    const q = await quote();
    if (!q) throw new Error($("quote").textContent);
    const expires = S.status.height + 20;
    const tok = (id) => (id === "civ1" ? "civ1" : { asset: id });
    const payload = S.frx
      ? { type: "route_swap", input: tok(q.input), output: tok(q.output), amount_in: q.amount, min_out: q.minOut, expires_at_height: expires }
      : { type: "swap", asset: q.route.asset, direction: q.route.direction, amount_in: q.amount, min_out: q.minOut, expires_at_height: expires };
    await submit(payload);
    const twoLegs = q.input !== "civ1" && q.output !== "civ1";
    notice(twoLegs
      ? "Swap submitted: the first leg filled; the second fills in the next block (if it can't, you receive CIV1)."
      : "Swap done (or refunded in full if the price moved past your minimum).", "ok");
    await refreshAll();
  });
}

// ---------- pools ----------

function setupPools() {
  const add = $("add-form");
  const other = () => {
    const f = new FormData(add);
    const p = S.pools.find((p) => p.asset === f.get("asset"));
    try {
      const civ1 = parseAmount(f.get("civ1"), CIV1_DECIMALS);
      const need = (civ1 * BigInt(p.pool.asset_reserve) + BigInt(p.pool.civ1_reserve) - 1n) / BigInt(p.pool.civ1_reserve);
      $("add-other").textContent = `and ${fmt(need, tokenInfo(p.asset).decimals)} ${symbol(p.asset)} at the pool's ratio`;
      return { p, civ1, need };
    } catch {
      $("add-other").textContent = "";
      return null;
    }
  };
  add.addEventListener("input", other);
  action(add, async () => {
    const o = other();
    if (!o) throw new Error("enter an amount of CIV1");
    const shares = (o.civ1 * BigInt(o.p.pool.total_shares)) / BigInt(o.p.pool.civ1_reserve);
    await submit({ type: "add_liquidity", asset: o.p.asset, civ1: o.civ1, asset_amount: o.need, min_shares: lessBps(shares, 100) });
    notice("Liquidity added.", "ok");
    await refreshAll();
  });

  const rem = $("remove-form");
  const out = async () => {
    const f = new FormData(rem);
    const p = S.pools.find((p) => p.asset === f.get("asset"));
    if (!p || !S.address) return null;
    const pct = parseFloat(f.get("percent"));
    if (!(pct > 0 && pct <= 100)) return null;
    const held = BigInt((await getOr(`pool/${p.asset}/position/${S.address}`, { shares: 0 })).shares);
    const shares = (held * BigInt(Math.round(pct * 100))) / 10000n;
    const total = BigInt(p.pool.total_shares);
    const t = (BigInt(p.pool.civ1_reserve) * shares) / total;
    const a = (BigInt(p.pool.asset_reserve) * shares) / total;
    $("remove-out").textContent = held === 0n ? "You have no shares in this pool." : `${shares} of your ${held} shares: about ${fmt(t, CIV1_DECIMALS)} CIV1 and ${fmt(a, tokenInfo(p.asset).decimals)} ${symbol(p.asset)}`;
    return shares > 0n ? { p, shares, t, a } : null;
  };
  rem.addEventListener("input", out);
  action(rem, async () => {
    const o = await out();
    if (!o) throw new Error("nothing to remove");
    await submit({ type: "remove_liquidity", asset: o.p.asset, shares: o.shares, min_civ1: lessBps(o.t, 100), min_asset: lessBps(o.a, 100) });
    notice("Liquidity removed.", "ok");
    await refreshAll();
  });
}

async function renderPools() {
  const box = $("pool-list");
  if (!S.pools.length) {
    box.replaceChildren(el("p", { class: "muted" }, S.status.protocol_version >= 4 ? "No pools yet: validators seed the first one from the liquidity bucket." : `Pools arrive with protocol 4 (the chain is on ${S.status.protocol_version}).`));
    return;
  }
  const rows = [];
  for (const p of S.pools) {
    const info = tokenInfo(p.asset);
    const price = (Number(p.pool.asset_reserve) / 10 ** info.decimals) / (Number(p.pool.civ1_reserve) / 1e9);
    let twap = "–";
    if (S.frx) {
      const t = await getOr(`frx/pool/${p.asset}/twap?window_ms=3600000`, null);
      if (t) twap = ((t.asset_per_civ1 * 1e9) / 10 ** info.decimals).toPrecision(6);
    }
    const status = p.factory?.status ?? (info.paused ? "PAUSED" : "ACTIVE");
    rows.push(el("tr", {},
      el("td", {}, `CIV1/${info.symbol}`),
      el("td", { class: "num" }, `${fmt(p.pool.civ1_reserve, CIV1_DECIMALS, 2)} / ${fmt(p.pool.asset_reserve, info.decimals, 2)}`),
      el("td", { class: "num" }, price.toPrecision(6)),
      el("td", { class: "num" }, twap),
      el("td", {}, el("span", { class: `pill ${status.toLowerCase()}` }, status)),
    ));
  }
  box.replaceChildren(el("table", {},
    el("thead", {}, el("tr", {}, ...["Pool", "Reserves", `Price (per CIV1)`, "1h average", "Status"].map((h) => el("th", {}, h)))),
    el("tbody", {}, ...rows)));
}

// ---------- bridge ----------

function setupBridge() {
  action($("withdraw-form"), async (f) => {
    const asset = f.get("asset");
    const amount = parseAmount(f.get("amount"), tokenInfo(asset).decimals);
    await submit({ type: "withdraw", asset, amount, eth_recipient: f.get("to").trim() });
    notice("Withdrawal recorded: the committee releases it on Base shortly.", "ok");
    await refreshAll();
  });
}

async function renderBridge() {
  const info = $("deposit-info");
  const committee = await getOr("bridge", null);
  if (!committee) {
    info.textContent = S.status.protocol_version >= 3 ? "No bridge committee has been named yet." : `The bridge arrives with protocol 3 (the chain is on ${S.status.protocol_version}).`;
    return;
  }
  const vault = committee.vault;
  const recipient = S.address ? `0x${S.address}` : "(unlock your wallet to see it)";
  const link = cfg.baseExplorer ? el("a", { href: `${cfg.baseExplorer}/address/${vault}`, target: "_blank", rel: "noopener" }, vault) : vault;
  info.className = "";
  info.replaceChildren(
    el("p", {}, "On Base (chain id ", String(committee.eth_chain_id), "), deposits go to the vault ", link, "."),
    el("ol", {},
      el("li", {}, "Approve the vault to spend the token (e.g. USDC) from your Base wallet."),
      el("li", {}, "Call ", el("code", {}, "deposit(amount, civ1Recipient)"), " on the vault with your CIV1 address as ", el("code", {}, "civ1Recipient"), ":"),
    ),
    el("p", {}, el("code", { class: "wrap" }, recipient)),
    el("p", { class: "muted small" }, `The committee mints it here once the Base block is final (about 15–30 minutes) and ${committee.threshold} of ${committee.members.length} members confirm.`),
  );
  if (!S.address) return;
  const rows = [];
  for (const a of S.assets) {
    for (let from = 0, n = 0; n < 10; n++) {
      const page = await getOr(`withdrawals/${a.id}?from=${from}&limit=100`, []);
      for (const w of page) if (w.from === S.address) rows.push(el("li", {}, `#${w.id}: ${fmt(w.amount, a.decimals)} ${a.symbol} to ${w.eth_recipient} (height ${w.height})`));
      if (page.length < 100) break;
      from += 100;
    }
  }
  $("withdrawals").replaceChildren(rows.length ? el("ul", {}, ...rows) : "None yet.");
}

// ---------- countries ----------

let countries = [];

function renderCountryRows() {
  const q = $("country-search").value.trim().toLowerCase();
  const rows = countries
    .filter((c) => !q || c.country.toLowerCase().includes(q) || c.iso_alpha2.toLowerCase() === q)
    .map((c) => el("tr", {},
      el("td", {}, c.country_index),
      el("td", {}, `${c.country} (${c.iso_alpha2})`),
      el("td", {}, el("span", { class: `pill ${c.status.toLowerCase()}` }, c.status)),
      el("td", {}, el("button", { class: "link", onclick: () => donate(c) }, "donate")),
    ));
  $("country-list").replaceChildren(el("table", {}, el("thead", {}, el("tr", {}, ...["#", "Country", "Status", ""].map((h) => el("th", {}, h)))), el("tbody", {}, ...rows)));
}

function donate(c) {
  showTab("wallet");
  const f = $("send-form");
  f.elements.to.value = c.donation_pool_address;
  f.elements.amount.focus();
  notice(`Donating to ${c.country}'s donation account. Donations can't be spent until a disbursement rule is decided.`);
}

async function renderCountries() {
  if (!S.frx) return;
  const reg = await getOr("civ1/countries", null);
  if (!reg) return;
  countries = reg.countries;
  $("country-list").className = "";
  renderCountryRows();
  const dex = await getOr("civ1/dex", { listings: [] });
  if (dex.listings.length) {
    $("listings").className = "";
    $("listings").replaceChildren(el("table", {},
      el("thead", {}, el("tr", {}, ...["Country", "Pool", "Fee", "Status", "Version"].map((h) => el("th", {}, h)))),
      el("tbody", {}, ...dex.listings.map((l) => el("tr", {},
        el("td", {}, `${l.country_id} ${l.iso}`), el("td", {}, `CIV1/${symbol(l.quote_asset)}`), el("td", {}, `${l.fee_bps / 100}%`),
        el("td", {}, l.chain_status), el("td", {}, l.version))))));
  }
}

// ---------- tabs and selects ----------

function fillSelect(sel, options, keep = true) {
  const prev = sel.value;
  sel.replaceChildren(...options.map(([v, label]) => el("option", { value: v }, label)));
  if (keep && options.some(([v]) => v === prev)) sel.value = prev;
}

function fillSelects() {
  const tokens = [["civ1", "CIV1"], ...S.assets.map((a) => [a.id, a.symbol])];
  const pooled = S.pools.map((p) => [p.asset, `CIV1/${symbol(p.asset)}`]);
  fillSelect($("send-form").elements.token, tokens);
  const swappable = [["civ1", "CIV1"], ...S.pools.map((p) => [p.asset, symbol(p.asset)])];
  fillSelect($("swap-form").elements.input, swappable);
  fillSelect($("swap-form").elements.output, swappable);
  if ($("swap-form").elements.input.value === $("swap-form").elements.output.value && swappable.length > 1) $("swap-form").elements.output.value = swappable[1][0];
  fillSelect($("add-form").elements.asset, pooled);
  fillSelect($("remove-form").elements.asset, pooled);
  fillSelect($("withdraw-form").elements.asset, S.assets.map((a) => [a.id, a.symbol]));
}

const TABS = ["wallet", "swap", "pools", "bridge", "countries"];

function showTab(name) {
  if (!TABS.includes(name)) name = "wallet";
  if (location.hash !== `#${name}`) history.replaceState(null, "", `#${name}`);
  for (const b of document.querySelectorAll("#tabs button")) b.classList.toggle("active", b.dataset.tab === name);
  for (const s of document.querySelectorAll("main > section")) s.hidden = s.id !== `tab-${name}`;
}

async function refreshAll() {
  try {
    await refreshChain();
    fillSelects();
    await Promise.all([refreshBalances(), renderPools(), renderBridge(), renderCountries()]);
  } catch (e) {
    $("net").textContent = `can't reach ${RPC}: ${e.message ?? e}`;
  }
}

async function main() {
  $("rpc-label").textContent = `RPC ${RPC}`;
  $("explorer-link").href = `${RPC}/explorer`;
  for (const b of document.querySelectorAll("#tabs button")) b.onclick = () => showTab(b.dataset.tab);
  $("country-search").addEventListener("input", renderCountryRows);
  showTab(location.hash.slice(1));
  window.addEventListener("hashchange", () => showTab(location.hash.slice(1)));
  document.addEventListener("click", touch);
  await init();
  upgradeStoredKeyfile();
  setupWallet();
  setupSwap();
  setupPools();
  setupBridge();
  showWallet();
  await refreshAll();
  setInterval(async () => {
    try {
      await refreshChain();
    } catch {
      /* shown on the next full refresh */
    }
  }, 10000);
}

main().catch((e) => notice(`Failed to start: ${e.message ?? e}`, "error"));
