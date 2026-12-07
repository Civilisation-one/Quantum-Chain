// End-to-end check of the browser wallet's WebAssembly against a real node, from Node.js:
// a transaction signed in WASM is accepted by the node, and an encrypted key file made in WASM
// works with the CLI (and the reverse).
//
//   node web/test/wallet-e2e.mjs <rpc url> <testnet dir> <civ1 binary>
//
// <testnet dir> is from `civ1 testnet`; its faucet.json pays for the test.

import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import init, * as w from "../dex/pkg/civ1_wallet.js";
import { parseJson, stringifyJson } from "../dex/json.js";

const [rpc, dir, bin] = process.argv.slice(2);
const wasm = new URL("../dex/pkg/civ1_wallet_bg.wasm", import.meta.url);
await init({ module_or_path: readFileSync(wasm) });

const get = async (path) => {
  const r = await fetch(`${rpc}/${path}`);
  const v = parseJson(await r.text());
  if (!r.ok) throw new Error(`${path}: ${v.error}`);
  return v;
};
const post = async (tx) => {
  const r = await fetch(`${rpc}/tx`, { method: "POST", headers: { "content-type": "application/json" }, body: tx });
  const v = parseJson(await r.text());
  if (!r.ok) throw new Error(`submit: ${v.error}`);
  return v;
};
const until = async (what, ok) => {
  for (let i = 0; i < 60; i++) {
    if (await ok()) return;
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`timed out: ${what}`);
};
const check = (cond, what) => {
  if (!cond) throw new Error(`FAILED: ${what}`);
  console.log(`ok - ${what}`);
};

const genesis = await get("genesis");
const status = await get("status");
const request = async (address, payload) =>
  stringifyJson({
    chain_id: genesis.chain_id,
    nonce: (await get(`account/${address}`)).nonce,
    min_fee: genesis.params.min_fee,
    protocol_version: Math.max(status.protocol_version, status.scheduled_upgrade?.version ?? 0),
    payload,
  });

// 1. The faucet's plaintext key file unlocks in WASM; a transfer signed there is accepted.
const faucetSeed = w.unlock_key(readFileSync(join(dir, "faucet.json"), "utf8"), "");
const faucet = JSON.parse(w.key_info_json(faucetSeed));
const seed = w.generate_seed();
const me = JSON.parse(w.key_info_json(seed));
check(me.address.length === 64 && me.address !== faucet.address, "a new key has its own 32-byte address");
const amount = 5_000_000_000n; // 5 CIV1, as an exact integer
await post(w.sign_tx(faucetSeed, await request(faucet.address, { type: "transfer", to: me.address, amount })));
await until("transfer finalised", async () => (await get(`account/${me.address}`)).balance === 5_000_000_000);
check(true, "a WASM-signed transfer is admitted and finalised");

// 2. A key file encrypted in WASM unlocks in WASM and works in the CLI.
const keyfile = w.encrypt_key(seed, "correct horse battery");
check(!keyfile.includes(seed), "the encrypted key file doesn't contain the seed");
check(w.unlock_key(keyfile, "correct horse battery") === seed, "it unlocks with the password");
let refused = false;
try {
  w.unlock_key(keyfile, "wrong password!!");
} catch (e) {
  refused = /wrong key password/.test(String(e.message ?? e));
}
check(refused, "a wrong password is refused");
const path = join(dir, "wasm-key.json");
writeFileSync(path, keyfile);
execFileSync(bin, ["transfer", "--rpc", rpc, "--key", path, "--to", faucet.address, "--amount", "1000000000"], {
  env: { ...process.env, CIV1_KEY_PASSWORD: "correct horse battery" },
});
await until("CLI transfer finalised", async () => (await get(`account/${me.address}`)).nonce === 1);
check(true, "the CLI signs with a key file made in the browser wallet");

// 3. A key file encrypted by the CLI unlocks in WASM.
const cliPath = join(dir, "cli-key.json");
execFileSync(bin, ["keygen", "--out", cliPath, "--encrypt"], { env: { ...process.env, CIV1_KEY_PASSWORD: "another long password" } });
const cliSeed = w.unlock_key(readFileSync(cliPath, "utf8"), "another long password");
check(JSON.parse(w.key_info_json(cliSeed)).address === JSON.parse(readFileSync(cliPath, "utf8")).address, "the browser wallet opens a CLI key file");

// A key file names its key's address. One that names another (a file from before addresses
// changed) is refused until corrected, and correcting it changes the address and nothing else.
const cliFile = readFileSync(cliPath, "utf8");
check(w.keyfile_address(cliFile) === JSON.parse(cliFile).address && w.upgrade_keyfile(cliFile) === cliFile, "a current key file is left exactly as it is");
const staleFile = JSON.stringify({ ...JSON.parse(cliFile), address: "cd".repeat(32) });
let staleRefused = 0;
for (const use of [() => w.unlock_key(staleFile, "another long password"), () => w.keyfile_address(staleFile)]) {
  try {
    use();
  } catch (e) {
    if (String(e.message ?? e).includes("key-upgrade")) staleRefused++;
  }
}
check(staleRefused === 2, "a key file naming a stale address is refused");
const corrected = w.upgrade_keyfile(staleFile);
check(w.keyfile_address(corrected) === JSON.parse(cliFile).address && w.unlock_key(corrected, "another long password") === cliSeed, "and opens once corrected, with the same key");

// 4. Amounts beyond 2^53 keep every digit through the JSON helpers.
const big = parseJson('{"a": 18446744073709551615, "b": 7}');
check(big.a === 18446744073709551615n && big.b === 7, "large integers parse exactly, small ones stay numbers");
check(stringifyJson({ a: 18446744073709551615n }) === '{"a":18446744073709551615}', "and serialise exactly");
console.log("all passed");
